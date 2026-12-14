import { File as FileI, FileText, FileCode, FileImage, FileVideo, FileAudio, FileArchive, Folder, Link, FileSpreadsheet, FileType, Cog, Disc, Database, FileKey } from '@lucide/svelte';

export interface Entry {
  name: string;
  path: string;
  kind: 'dir' | 'file' | 'symlink' | 'shortcut';
  size: number;
  mtime: number;
  ctime: number;
  hidden: boolean;
  readonly: boolean;
  ext: string;
  target: string | null;
  target_dir: boolean;
}

const CODE = 'js mjs cjs ts tsx jsx json jsonc rs go py rb php java kt kts c h cc cpp hpp cs swift m mm scala lua pl sh bash zsh fish ps1 psm1 psd1 bat cmd vbs sql html htm css scss sass less vue svelte xml yaml yml toml ini cfg conf env dockerfile makefile cmake gradle r dart ex exs erl hs ml clj nim zig v sol graphql proto tf hcl nix'.split(' ');
const TEXT = 'txt md markdown log csv tsv rst tex srt vtt nfo diff patch gitignore gitattributes editorconfig properties reg inf lst'.split(' ');
const IMAGE = 'png jpg jpeg gif webp bmp svg ico avif tif tiff heic'.split(' ');
const VIDEO = 'mp4 webm mkv mov avi m4v wmv ogv'.split(' ');
const AUDIO = 'mp3 wav flac ogg m4a aac opus wma'.split(' ');
const ARCHIVE = 'zip 7z rar tar gz tgz bz2 xz zst cab'.split(' ');

export const isCode = (e: string) => CODE.includes(e);
export const isText = (e: string) => isCode(e) || TEXT.includes(e);
export const isImage = (e: string) => IMAGE.includes(e) && e !== 'heic' && e !== 'tif' && e !== 'tiff';
export const isVideo = (e: string) => VIDEO.includes(e);
export const isAudio = (e: string) => AUDIO.includes(e);
export const isPdf = (e: string) => e === 'pdf';
export const thumbable = (e: string) => IMAGE.includes(e) && e !== 'svg';

export function iconFor(en: Entry) {
  if (en.kind === 'dir' || (en.kind === 'symlink' && en.target_dir)) return Folder;
  if (en.kind === 'shortcut') return en.target_dir ? Folder : Link;
  const e = en.ext;
  if (isCode(e)) return FileCode;
  if (isText(e)) return FileText;
  if (IMAGE.includes(e)) return FileImage;
  if (isVideo(e)) return FileVideo;
  if (isAudio(e)) return FileAudio;
  if (ARCHIVE.includes(e)) return FileArchive;
  if (['xls', 'xlsx', 'ods'].includes(e)) return FileSpreadsheet;
  if (['doc', 'docx', 'odt', 'rtf', 'pdf'].includes(e)) return FileType;
  if (['exe', 'msi', 'dll', 'sys', 'app', 'appimage', 'deb', 'rpm'].includes(e)) return Cog;
  if (['iso', 'img', 'vhd', 'vhdx', 'dmg'].includes(e)) return Disc;
  if (['db', 'sqlite', 'mdb'].includes(e)) return Database;
  if (['pem', 'key', 'crt', 'cer', 'pfx', 'p12'].includes(e)) return FileKey;
  return FileI;
}

export function iconColor(en: Entry) {
  if (en.kind === 'dir' || en.target_dir) return '#e7a33e';
  const e = en.ext;
  if (isCode(e)) return '#9b6cf0';
  if (IMAGE.includes(e)) return '#2fb47c';
  if (isVideo(e) || isAudio(e)) return '#e5534b';
  if (ARCHIVE.includes(e)) return '#c08a3e';
  return 'var(--fg-3)';
}

/** Breadcrumb segments with their full paths, for Windows and POSIX paths. */
export function crumbs(path: string): { name: string; path: string }[] {
  if (!path) return [];
  const win = /^[a-zA-Z]:[\\/]?/.test(path) || path.startsWith('\\\\');
  if (win) {
    const parts = path.replace(/\//g, '\\').split('\\').filter(Boolean);
    const out: { name: string; path: string }[] = [];
    let acc = path.startsWith('\\\\') ? '\\\\' : '';
    parts.forEach((p, i) => {
      acc = i === 0 ? acc + p + (path.startsWith('\\\\') ? '' : '\\') : acc + (acc.endsWith('\\') ? '' : '\\') + p;
      out.push({ name: p, path: acc });
    });
    return out;
  }
  const parts = path.split('/').filter(Boolean);
  const out = [{ name: '/', path: '/' }];
  let acc = '';
  for (const p of parts) {
    acc += '/' + p;
    out.push({ name: p, path: acc });
  }
  return out;
}

export function join(dir: string, name: string, sep: string) {
  if (dir.endsWith('/') || dir.endsWith('\\')) return dir + name;
  return dir + sep + name;
}

export function baseName(p: string) {
  return p.split(/[\\/]/).filter(Boolean).pop() ?? p;
}
