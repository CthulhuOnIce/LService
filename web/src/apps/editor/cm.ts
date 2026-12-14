// CodeMirror setup shared by the editor tabs.
import { EditorView, keymap, lineNumbers, highlightActiveLineGutter, highlightSpecialChars, drawSelection, dropCursor, rectangularSelection, crosshairCursor, highlightActiveLine } from '@codemirror/view';
import { EditorState, Compartment, type Extension } from '@codemirror/state';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { foldGutter, indentOnInput, syntaxHighlighting, defaultHighlightStyle, bracketMatching, foldKeymap, indentUnit, LanguageDescription } from '@codemirror/language';
import { searchKeymap, highlightSelectionMatches, gotoLine } from '@codemirror/search';
import { autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete';
import { lintKeymap } from '@codemirror/lint';
import { languages } from '@codemirror/language-data';
import { oneDark } from '@codemirror/theme-one-dark';

export const comp = {
  lang: new Compartment(),
  theme: new Compartment(),
  wrap: new Compartment(),
  font: new Compartment(),
  ro: new Compartment(),
  indent: new Compartment(),
};

export interface Prefs {
  dark: boolean;
  wrap: boolean;
  fontSize: number;
  tabSize: number;
}

const light = EditorView.theme({ '&': { backgroundColor: 'var(--bg)' }, '.cm-gutters': { backgroundColor: 'var(--bg-2)', borderRight: '1px solid var(--line)' } }, { dark: false });

export const themeExt = (dark: boolean): Extension => (dark ? [oneDark, EditorView.theme({ '&': { backgroundColor: '#0f1117' }, '.cm-gutters': { backgroundColor: '#0f1117' } }, { dark: true })] : [light, syntaxHighlighting(defaultHighlightStyle, { fallback: true })]);
export const fontExt = (px: number): Extension => EditorView.theme({ '&': { fontSize: px + 'px' }, '.cm-content, .cm-gutters': { fontFamily: 'var(--mono)' } });
export const indentExt = (n: number): Extension => [EditorState.tabSize.of(n), indentUnit.of(' '.repeat(n))];

export function createState(doc: string, p: Prefs, readonly: boolean, onChange: (s: EditorState, docChanged: boolean) => void, saveCmd: () => boolean): EditorState {
  return EditorState.create({
    doc,
    extensions: [
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      history(),
      foldGutter(),
      drawSelection(),
      dropCursor(),
      EditorState.allowMultipleSelections.of(true),
      indentOnInput(),
      bracketMatching(),
      closeBrackets(),
      autocompletion(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      keymap.of([
        { key: 'Mod-s', run: saveCmd, preventDefault: true },
        { key: 'Mod-g', run: gotoLine, preventDefault: true },
        ...closeBracketsKeymap,
        ...defaultKeymap,
        ...searchKeymap,
        ...historyKeymap,
        ...foldKeymap,
        ...completionKeymap,
        ...lintKeymap,
        indentWithTab,
      ]),
      comp.lang.of([]),
      comp.theme.of(themeExt(p.dark)),
      comp.wrap.of(p.wrap ? EditorView.lineWrapping : []),
      comp.font.of(fontExt(p.fontSize)),
      comp.ro.of(EditorState.readOnly.of(readonly)),
      comp.indent.of(indentExt(p.tabSize)),
      EditorView.updateListener.of((u) => {
        if (u.docChanged || u.selectionSet) onChange(u.state, u.docChanged);
      }),
    ],
  });
}

export function findLanguage(name: string): LanguageDescription | null {
  const lower = name.toLowerCase();
  const special: Record<string, string> = { dockerfile: 'Dockerfile', makefile: 'Shell', '.bashrc': 'Shell', '.zshrc': 'Shell', '.profile': 'Shell', 'cmakelists.txt': 'CMake' };
  if (special[lower]) return LanguageDescription.matchLanguageName(languages, special[lower]) ?? null;
  if (/\.(ps1|psm1|psd1)$/.test(lower)) return LanguageDescription.matchLanguageName(languages, 'PowerShell') ?? null;
  if (/\.(bat|cmd)$/.test(lower)) return LanguageDescription.matchLanguageName(languages, 'Shell') ?? null;
  if (/\.(conf|cfg|reg|inf)$/.test(lower)) return LanguageDescription.matchLanguageName(languages, 'Properties files') ?? null;
  if (lower.endsWith('.svelte') || lower.endsWith('.vue')) return LanguageDescription.matchLanguageName(languages, lower.endsWith('.vue') ? 'Vue' : 'HTML') ?? null;
  return LanguageDescription.matchFilename(languages, name);
}

export const languageNames = () => languages.map((l) => l.name).sort((a, b) => a.localeCompare(b));
export const languageByName = (n: string) => LanguageDescription.matchLanguageName(languages, n, true);
export { EditorView, EditorState };
