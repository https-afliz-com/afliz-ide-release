import { useEffect, useRef } from 'react';
import Editor, { loader, type OnMount } from '@monaco-editor/react';
import * as monaco from 'monaco-editor';
import EditorWorker from 'monaco-editor/editor/editor.worker?worker';
import JsonWorker from 'monaco-editor/language/json/json.worker?worker';
import CssWorker from 'monaco-editor/language/css/css.worker?worker';
import HtmlWorker from 'monaco-editor/language/html/html.worker?worker';
import TsWorker from 'monaco-editor/language/typescript/ts.worker?worker';
import { useT } from '../i18n';

// Bundle Monaco locally (no CDN): the desktop app serves the UI itself and must work offline.
self.MonacoEnvironment = {
  getWorker(_id: string, label: string) {
    if (label === 'json') return new JsonWorker();
    if (label === 'css' || label === 'scss' || label === 'less') return new CssWorker();
    if (label === 'html' || label === 'handlebars' || label === 'razor') return new HtmlWorker();
    if (label === 'typescript' || label === 'javascript') return new TsWorker();
    return new EditorWorker();
  },
};
loader.config({ monaco });

/** Monaco language id for a path (Monaco's own registry knows extensions; a few special file names added). */
function languageFor(path: string): string {
  const name = path.split('/').pop()!.toLowerCase();
  if (name === 'dockerfile' || name.endsWith('.dockerfile')) return 'dockerfile';
  if (name === 'makefile') return 'plaintext';
  const ext = name.includes('.') ? `.${name.split('.').pop()}` : '';
  const lang = monaco.languages.getLanguages().find((l) => l.extensions?.includes(ext) || l.filenames?.map((f) => f.toLowerCase()).includes(name));
  return lang?.id ?? 'plaintext';
}

export function CodeEditor({ path, value, onChange, onSave, theme }: {
  path: string; value: string; onChange(v: string): void; onSave(value: string): void; theme: 'dark' | 'light';
}) {
  // Monaco binds commands once; keep the latest save handler in a ref.
  const t = useT();
  const save = useRef(onSave); save.current = onSave;
  const mounted = useRef<monaco.editor.IStandaloneCodeEditor | null>(null);
  const onMount: OnMount = (ed) => {
    mounted.current = ed;
    ed.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => save.current(ed.getValue()));
    ed.focus();
  };
  useEffect(() => () => { mounted.current = null; }, []);
  return (
    <div className="monaco-host" dir="ltr" aria-label={t('Editing {path}', { path })}>
      <Editor
        path={path} defaultLanguage={languageFor(path)} value={value} theme={theme === 'dark' ? 'vs-dark' : 'vs'}
        onChange={(v) => onChange(v ?? '')} onMount={onMount}
        loading={<div className="empty">{t('Loading editor…')}</div>}
        options={{
          fontSize: 13, fontFamily: "'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace", fontLigatures: true,
          minimap: { enabled: true, scale: 1 }, smoothScrolling: true, scrollBeyondLastLine: false, automaticLayout: true,
          renderWhitespace: 'selection', bracketPairColorization: { enabled: true }, tabSize: 2, wordWrap: 'off',
        }}
      />
    </div>
  );
}
