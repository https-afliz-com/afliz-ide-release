import type { GitStatus } from '@koy/shared';
import { tk } from '../i18n';

/** VS Code-style Git decorations from a porcelain status code (`M`, `A`, `??`, `D`, `R`, `UU` …). */
interface GitDecor { letter: string; cls: string; title: string }
export function gitDecor(status: string): GitDecor {
  const s = status.trim();
  if (/U|AA|DD/.test(s) && s !== '??') return { letter: '!', cls: 'git-conflict', title: tk('Merge conflict') };
  if (s === '??') return { letter: 'U', cls: 'git-added', title: tk('Untracked (new file)') };
  if (s.includes('A')) return { letter: 'A', cls: 'git-added', title: tk('Added') };
  if (s.includes('D')) return { letter: 'D', cls: 'git-deleted', title: tk('Deleted') };
  if (s.includes('R')) return { letter: 'R', cls: 'git-renamed', title: tk('Renamed') };
  return { letter: 'M', cls: 'git-modified', title: tk('Modified') };
}

/** path → decoration for changed files, plus folders that contain changes (they take the strongest child color). */
export function decorations(st: GitStatus | null | undefined): Map<string, GitDecor> {
  const out = new Map<string, GitDecor>();
  const rank = (d: GitDecor) => ['git-conflict', 'git-deleted', 'git-modified', 'git-renamed', 'git-added'].indexOf(d.cls);
  for (const f of st?.files ?? []) {
    const p = f.path.replace(/\/$/, ''); const d = gitDecor(f.status);
    out.set(p, d);
    const parts = p.split('/');
    for (let i = parts.length - 1; i > 0; i--) {
      const dir = parts.slice(0, i).join('/'); const prev = out.get(dir);
      if (!prev || rank(d) < rank(prev)) out.set(dir, { letter: '●', cls: d.cls, title: tk('Contains changes') });
    }
  }
  return out;
}
