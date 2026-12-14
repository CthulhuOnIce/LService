// Pointer, touch and keyboard handling for the remote desktop viewer.
//
// Modes:
// - mouse:    the local pointer maps directly onto the remote screen (desktop browsers, iPad
//             with a trackpad). Wheel scrolls.
// - trackpad: the phone screen is a laptop trackpad. One finger moves the cursor, tap
//             clicks, tap-and-drag drags, two-finger tap right-clicks, two fingers scroll,
//             pinch zooms, long press right-clicks. Pushing the cursor past a screen edge
//             onto another monitor switches to that monitor.
// - touch:    the remote screen behaves like a touch screen: tap clicks where you tap,
//             one finger drags, long press right-clicks, two fingers scroll / pinch zoom.
//
// Two-finger horizontal swipes that start at the left/right edge switch monitors in every
// touch mode.
import { displayAt, type DisplayInfo } from './proto';

export type InputMode = 'mouse' | 'trackpad' | 'touch';

export interface View {
  /** Region shown (virtual desktop coordinates). */
  region: { x: number; y: number; width: number; height: number };
  displays: DisplayInfo[];
  /** Screen px per remote px, including zoom. */
  scale: number;
  /** Container-relative position of the region's top-left corner. */
  left: number;
  top: number;
}

export interface InputHost {
  send(msg: any): void;
  view(): View;
  zoomBy(factor: number, cx: number, cy: number): void;
  panBy(dx: number, dy: number): void;
  /** Ask to switch to a display (edge switching / swipes). */
  switchDisplay(index: number | 'next' | 'prev'): void;
  /** Local (trackpad) cursor moved: update overlay, auto-pan. */
  cursorMoved(gx: number, gy: number): void;
  mode(): InputMode;
  edgeSwitch(): boolean;
  haptic(): void;
  /** Three-finger swipe: up shows the keyboard and extra keys, down hides the keyboard. */
  keyboard(show: boolean): void;
}

const TAP_MS = 220;
const TAP_SLOP = 10;
const HOLD_MS = 480;
const DOUBLE_TAP_MS = 320;

interface Touch {
  id: number;
  x: number;
  y: number;
  sx: number;
  sy: number;
  t0: number;
}

export class InputController {
  /** Global cursor position as we believe it is (trackpad mode). */
  gx = 0;
  gy = 0;
  private touches = new Map<number, Touch>();
  private maxTouches = 0;
  private gesture: 'none' | 'move' | 'drag' | 'scroll' | 'pinch' | 'swipe' = 'none';
  private lastTapEnd = 0;
  private lastTapPos = { x: 0, y: 0 };
  private holdTimer: number | null = null;
  private held = false;
  private buttonsDown = new Set<number>();
  private pendingMove: { x: number; y: number } | null = null;
  private raf = 0;
  private scrollAcc = { x: 0, y: 0 };
  private pinch0 = { d: 0, cx: 0, cy: 0 };
  private swipe = { start: 0, done: false };
  private three = { y0: 0, done: false };
  private lastMoveT = 0;

  constructor(
    private el: HTMLElement,
    private host: InputHost,
  ) {}

  // ---------- helpers ----------
  private rel(e: { clientX: number; clientY: number }) {
    const r = this.el.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }

  /** Container point → global remote coordinates. */
  toGlobal(px: number, py: number) {
    const v = this.host.view();
    return { x: v.region.x + (px - v.left) / v.scale, y: v.region.y + (py - v.top) / v.scale };
  }

  private clampGlobal(x: number, y: number) {
    const v = this.host.view();
    if (displayAt(v.displays, x, y)) return { x, y };
    // outside every display: clamp into the nearest one
    let best = { x, y, d: Infinity };
    for (const d of v.displays.length ? v.displays : [{ ...v.region } as any]) {
      const cx = Math.min(Math.max(x, d.x), d.x + d.width - 1);
      const cy = Math.min(Math.max(y, d.y), d.y + d.height - 1);
      const dist = (cx - x) ** 2 + (cy - y) ** 2;
      if (dist < best.d) best = { x: cx, y: cy, d: dist };
    }
    return { x: best.x, y: best.y };
  }

  private queueMove(x: number, y: number) {
    this.pendingMove = { x, y };
    if (!this.raf) {
      this.raf = requestAnimationFrame(() => {
        this.raf = 0;
        if (this.pendingMove) {
          this.host.send({ t: 'm', x: Math.round(this.pendingMove.x), y: Math.round(this.pendingMove.y), g: true });
          this.pendingMove = null;
        }
      });
    }
  }

  private flushMove() {
    if (this.raf) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
    if (this.pendingMove) {
      this.host.send({ t: 'm', x: Math.round(this.pendingMove.x), y: Math.round(this.pendingMove.y), g: true });
      this.pendingMove = null;
    }
  }

  private button(b: number, down: boolean) {
    this.flushMove();
    if (down) this.buttonsDown.add(b);
    else this.buttonsDown.delete(b);
    this.host.send({ t: 'b', b, d: down });
  }

  click(b = 0) {
    this.button(b, true);
    this.button(b, false);
  }

  /** Server told us where the cursor is (display-local + region origin). */
  syncCursor(gx: number, gy: number) {
    if (this.gesture === 'none' || this.host.mode() !== 'trackpad') {
      this.gx = gx;
      this.gy = gy;
    }
  }

  releaseAll() {
    for (const b of [...this.buttonsDown]) this.button(b, false);
    this.cancelHold();
    this.touches.clear();
    this.gesture = 'none';
  }

  // ---------- mouse ----------
  pointerDown(e: PointerEvent) {
    if (e.pointerType !== 'mouse' && this.host.mode() !== 'mouse') return this.touchDown(e);
    this.el.setPointerCapture?.(e.pointerId);
    const p = this.rel(e);
    const g = this.toGlobal(p.x, p.y);
    this.queueMove(g.x, g.y);
    this.button(e.button, true);
    e.preventDefault();
  }

  pointerMove(e: PointerEvent) {
    if (e.pointerType !== 'mouse' && this.host.mode() !== 'mouse') return this.touchMove(e);
    const events = (e as any).getCoalescedEvents?.() ?? [e];
    const last = events[events.length - 1] ?? e;
    const p = this.rel(last);
    const g = this.toGlobal(p.x, p.y);
    this.gx = g.x;
    this.gy = g.y;
    this.queueMove(g.x, g.y);
  }

  pointerUp(e: PointerEvent) {
    if (e.pointerType !== 'mouse' && this.host.mode() !== 'mouse') return this.touchUp(e);
    if (this.buttonsDown.has(e.button)) this.button(e.button, false);
    e.preventDefault();
  }

  wheel(e: WheelEvent) {
    e.preventDefault();
    if (e.ctrlKey && !e.altKey && e.deltaMode === 0 && Math.abs(e.deltaY) < 50 && !Number.isInteger(e.deltaY)) {
      // trackpad pinch on desktop browsers → zoom the view
      const p = this.rel(e);
      this.host.zoomBy(Math.exp(-e.deltaY / 100), p.x, p.y);
      return;
    }
    const unit = e.deltaMode === 1 ? 1 / 3 : e.deltaMode === 2 ? 3 : 1 / 100;
    this.host.send({ t: 'w', dx: e.deltaX * unit, dy: e.deltaY * unit });
  }

  // ---------- touch ----------
  private cancelHold() {
    if (this.holdTimer) clearTimeout(this.holdTimer);
    this.holdTimer = null;
  }

  private touchDown(e: PointerEvent) {
    e.preventDefault();
    this.el.setPointerCapture?.(e.pointerId);
    const p = this.rel(e);
    this.touches.set(e.pointerId, { id: e.pointerId, x: p.x, y: p.y, sx: p.x, sy: p.y, t0: performance.now() });
    this.maxTouches = Math.max(this.maxTouches, this.touches.size);
    const mode = this.host.mode();
    if (this.touches.size === 1) {
      this.gesture = 'none';
      this.held = false;
      const now = performance.now();
      const nearLast = Math.hypot(p.x - this.lastTapPos.x, p.y - this.lastTapPos.y) < 40;
      if (mode === 'trackpad' && now - this.lastTapEnd < DOUBLE_TAP_MS && nearLast) {
        // tap-and-drag: press now, release on lift
        this.gesture = 'drag';
        this.lastTapEnd = 0;
        this.button(0, true);
      } else {
        this.holdTimer = window.setTimeout(() => {
          this.holdTimer = null;
          if (this.touches.size !== 1 || this.gesture !== 'none') return;
          this.held = true;
          this.host.haptic();
          if (mode === 'touch') {
            const g = this.toGlobal(p.x, p.y);
            this.queueMove(g.x, g.y);
          }
          this.click(2);
        }, HOLD_MS);
      }
    } else {
      this.cancelHold();
      if (this.gesture === 'drag' && this.touches.size === 2) {
        // second finger during drag: keep dragging with the first
        return;
      }
      if (this.touches.size === 2) {
        const [a, b] = [...this.touches.values()];
        this.pinch0 = { d: Math.hypot(a.x - b.x, a.y - b.y), cx: (a.x + b.x) / 2, cy: (a.y + b.y) / 2 };
        const w = this.el.clientWidth;
        const edge = Math.min(a.sx, b.sx) < 32 || Math.max(a.sx, b.sx) > w - 32;
        this.swipe = { start: edge ? (a.sx + b.sx) / 2 : -1, done: false };
        this.scrollAcc = { x: 0, y: 0 };
        this.gesture = 'none';
      } else if (this.touches.size === 3) {
        const ts = [...this.touches.values()];
        // a three-finger tap is a middle click; a vertical swipe shows or hides the keyboard
        this.three = { y0: ts.reduce((s, t) => s + t.y, 0) / 3, done: false };
      }
    }
  }

  private touchMove(e: PointerEvent) {
    const t = this.touches.get(e.pointerId);
    if (!t) return;
    e.preventDefault();
    const p = this.rel(e);
    const dx = p.x - t.x,
      dy = p.y - t.y;
    t.x = p.x;
    t.y = p.y;
    const mode = this.host.mode();
    const moved = Math.hypot(t.x - t.sx, t.y - t.sy) > TAP_SLOP;
    if (moved) this.cancelHold();

    if (this.touches.size === 1 || this.gesture === 'drag') {
      if (this.touches.size > 1 && e.pointerId !== [...this.touches.keys()][0]) return;
      if (this.gesture === 'none' && !moved) return;
      if (mode === 'trackpad') {
        if (this.gesture === 'none') this.gesture = 'move';
        const v = this.host.view();
        const now = performance.now();
        const dt = Math.max(1, now - this.lastMoveT);
        this.lastMoveT = now;
        const speed = Math.hypot(dx, dy) / dt; // px per ms
        const accel = Math.min(3, 1 + Math.max(0, speed - 0.25) * 1.6);
        const k = (1.1 / v.scale) * accel * (v.scale < 0.5 ? 0.7 : 1);
        let nx = this.gx + dx * k,
          ny = this.gy + dy * k;
        if (this.host.edgeSwitch()) {
          const d = displayAt(v.displays, nx, ny);
          const r = v.region;
          const inRegion = nx >= r.x && ny >= r.y && nx < r.x + r.width && ny < r.y + r.height;
          if (d && !inRegion) this.host.switchDisplay(d.index);
        }
        const c = this.clampGlobal(nx, ny);
        this.gx = c.x;
        this.gy = c.y;
        this.queueMove(c.x, c.y);
        this.host.cursorMoved(c.x, c.y);
      } else {
        // direct touch: first movement presses the button at the start point
        if (this.gesture === 'none') {
          this.gesture = 'drag';
          const g = this.toGlobal(t.sx, t.sy);
          this.flushMove();
          this.host.send({ t: 'm', x: Math.round(g.x), y: Math.round(g.y), g: true });
          this.button(0, true);
        }
        const g = this.toGlobal(p.x, p.y);
        this.gx = g.x;
        this.gy = g.y;
        this.queueMove(g.x, g.y);
      }
      return;
    }

    if (this.touches.size === 3) {
      if (this.three.done) return;
      const y = [...this.touches.values()].reduce((s, t) => s + t.y, 0) / 3;
      if (Math.abs(y - this.three.y0) > 60) {
        this.three.done = true;
        this.gesture = 'swipe';
        this.host.haptic();
        this.host.keyboard(y < this.three.y0);
      }
      return;
    }

    if (this.touches.size === 2) {
      const [a, b] = [...this.touches.values()];
      const d = Math.hypot(a.x - b.x, a.y - b.y);
      const cx = (a.x + b.x) / 2,
        cy = (a.y + b.y) / 2;
      // edge swipe → switch monitor
      if (this.swipe.start >= 0 && !this.swipe.done) {
        const dist = cx - this.swipe.start;
        if (Math.abs(dist) > 90 && Math.abs(cy - this.pinch0.cy) < 60) {
          this.swipe.done = true;
          this.gesture = 'swipe';
          this.host.haptic();
          this.host.switchDisplay(dist < 0 ? 'next' : 'prev');
          return;
        }
      }
      if (this.gesture === 'swipe') return;
      if (this.gesture === 'none') {
        if (Math.abs(d - this.pinch0.d) > 24) this.gesture = 'pinch';
        else if (Math.hypot(cx - this.pinch0.cx, cy - this.pinch0.cy) > 8) {
          this.gesture = 'scroll';
          if (this.host.mode() === 'touch') {
            // scroll what's under the fingers
            const g = this.toGlobal(cx, cy);
            this.queueMove(g.x, g.y);
          }
        }
      }
      if (this.gesture === 'pinch') {
        this.host.zoomBy(d / this.pinch0.d, cx, cy);
        this.host.panBy(cx - this.pinch0.cx, cy - this.pinch0.cy);
        this.pinch0 = { d, cx, cy };
      } else if (this.gesture === 'scroll') {
        const sdx = cx - this.pinch0.cx,
          sdy = cy - this.pinch0.cy;
        this.pinch0.cx = cx;
        this.pinch0.cy = cy;
        // natural scrolling: content follows the fingers
        this.scrollAcc.x -= sdx / 40;
        this.scrollAcc.y -= sdy / 40;
        const sx = Math.trunc(this.scrollAcc.x * 4) / 4,
          sy = Math.trunc(this.scrollAcc.y * 4) / 4;
        if (sx || sy) {
          this.scrollAcc.x -= sx;
          this.scrollAcc.y -= sy;
          this.host.send({ t: 'w', dx: sx, dy: sy });
        }
      }
    }
  }

  private touchUp(e: PointerEvent) {
    const t = this.touches.get(e.pointerId);
    if (!t) return;
    e.preventDefault();
    this.touches.delete(e.pointerId);
    this.cancelHold();
    const mode = this.host.mode();
    const dur = performance.now() - t.t0;
    const tapLike = dur < TAP_MS + 80 && Math.hypot(t.x - t.sx, t.y - t.sy) < TAP_SLOP;

    if (this.touches.size > 0) {
      // a finger lifted mid-gesture; finish 2-finger tap on the last lift
      return;
    }
    const fingers = this.maxTouches;
    this.maxTouches = 0;
    const g0 = this.gesture;
    this.gesture = 'none';

    if (g0 === 'drag') {
      this.button(0, false);
      return;
    }
    if (this.held || g0 !== 'none') return;
    if (!tapLike && fingers === 1) return;

    if (fingers === 2) {
      if (mode === 'touch') {
        const g = this.toGlobal(t.x, t.y);
        this.queueMove(g.x, g.y);
      }
      this.click(2);
      return;
    }
    if (fingers === 3) {
      this.click(1);
      return;
    }
    if (mode === 'touch') {
      const g = this.toGlobal(t.sx, t.sy);
      this.gx = g.x;
      this.gy = g.y;
      this.flushMove();
      this.host.send({ t: 'm', x: Math.round(g.x), y: Math.round(g.y), g: true });
    }
    this.click(0);
    this.lastTapEnd = performance.now();
    this.lastTapPos = { x: t.x, y: t.y };
  }

  pointerCancel(e: PointerEvent) {
    this.touches.delete(e.pointerId);
    if (this.touches.size === 0) {
      if (this.gesture === 'drag') this.button(0, false);
      this.gesture = 'none';
      this.maxTouches = 0;
      this.cancelHold();
    }
  }
}
