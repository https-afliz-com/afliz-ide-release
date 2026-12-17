import { Fragment, type ReactNode } from 'react';

/**
 * A translated sentence with elements in it, kept whole so each language can order it:
 * rich(t('Copy {name} now'), { name: <b>{n}</b> }), and <b>…</b> / <code>…</code> inside the text itself:
 * rich(t('Open <b>Tasks</b> to follow them')).
 */
export const rich = (s: string, nodes: Record<string, ReactNode> = {}) =>
  s.split(/(<b>.*?<\/b>|<code>.*?<\/code>|\{\w+\})/).map((p, i) => {
    if (!(i % 2)) return p;
    const tag = /^<(b|code)>(.*)<\/\1>$/.exec(p);
    if (tag) return tag[1] === 'b' ? <b key={i}>{tag[2]}</b> : <code key={i}>{tag[2]}</code>;
    const k = p.slice(1, -1);
    return <Fragment key={i}>{nodes[k] ?? p}</Fragment>;
  });
