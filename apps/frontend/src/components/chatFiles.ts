// Files dropped on the chat, pasted or picked with the paperclip: they wait as chips above the message box and go with
// the message as its attachments — never copied into the project (crates/koy-gateway/src/chat_files.rs takes them).
// Text files go as text, cut to 60,000 characters the way the gateway cuts them (a quarter from the start, the rest
// from the end: a log ends with the error); images as images, scaled down to 2,000 px; PDFs and other files by name.
// Like KOY Agents' src/lib/files.ts, but for any kind of file and up to 10 at a time.
//
// Nothing is imported at run time: scripts/chat-files.test.mjs loads this file in Node.

export const MAX_FILES = 10;
export const MAX_FILE_BYTES = 10 * 1024 * 1024;
export const MAX_TOTAL_BYTES = 25 * 1024 * 1024;
/** Characters of a text file the model gets (the gateway's TEXT_CAP). */
export const TEXT_CAP = 60_000;
/** Longest side of an image sent to the model; bigger ones are scaled down (models scale them down anyway). */
const MAX_SIDE = 2000;
/** Images up to this size within MAX_SIDE go as they are. */
const KEEP_BYTES = 3.5 * 1024 * 1024;
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

export type FileKind = 'text' | 'image' | 'pdf' | 'file';
/** An attachment as it is sent (SendMessageRequest.attachments). */
export interface ChatFile { name: string; kind: FileKind; size: number; mime?: string; text?: string; data?: string; truncated?: boolean }
export type FileNote = 'truncated' | 'not-seen' | 'not-read';

const TEXT_EXT = /\.(txt|text|md|markdown|mdx|rst|adoc|log|out|err|trace|csv|tsv|json|jsonc|jsonl|ndjson|xml|html?|svg|ya?ml|toml|ini|cfg|conf|properties|lock|diff|patch|sql|graphql|gql|proto|[cm]?[jt]sx?|vue|svelte|astro|py|pyi|rb|go|rs|java|kts?|scala|swift|mm?|c|h|cc|cpp|hpp|cs|fs|php|pl|lua|r|dart|exs?|erl|hs|clj|sh|bash|zsh|fish|ps1|bat|cmd|css|scss|sass|less|tf|hcl|gradle|cmake|mk|srt|vtt|ics|vcf|tex|bib|ipynb|env)$/i;
const TEXT_NAMES = /^(dockerfile|makefile|procfile|gemfile|rakefile|readme|license|changelog|\.[\w.-]+)$/i;

/** What a file is, by its type and name. */
export function kindOf(name: string, mime = ''): FileKind {
  const m = mime.toLowerCase();
  if (IMAGE_TYPES.includes(m) || (!m && /\.(png|jpe?g|gif|webp)$/i.test(name))) return 'image';
  if (m === 'application/pdf' || /\.pdf$/i.test(name)) return 'pdf';
  if (m.startsWith('text/') || /json|xml|yaml|toml|javascript|typescript|ecmascript|csv|x-sh|sql|x-log/.test(m) || TEXT_EXT.test(name) || TEXT_NAMES.test(name)) return 'text';
  return 'file';
}

/** At most TEXT_CAP characters: a quarter from the start, the rest from the end, with a line saying how much was cut. */
export function clip(text: string, cap = TEXT_CAP): { text: string; truncated: boolean } {
  if (text.length <= cap) return { text, truncated: false };
  const keep = cap - 100; // room for the line that says what was cut, so the gateway doesn't cut it again
  const head = Math.floor(keep / 4); const tail = keep - head;
  // Never split a character in two (a UTF-16 surrogate pair).
  let a = head; if (/[\uD800-\uDBFF]/.test(text[a - 1] ?? '')) a--;
  let b = text.length - tail; if (/[\uDC00-\uDFFF]/.test(text[b] ?? '')) b++;
  return { text: `${text.slice(0, a)}\n… [${b - a} characters cut] …\n${text.slice(b)}`, truncated: true };
}

/** A pasted screenshot comes as "image.png": give it a name of its own. */
export function pastedName(name: string, mime: string, now = new Date()): string {
  if (name && !/^image\.(png|jpe?g|gif|webp)$/i.test(name)) return name;
  const ext = /\/(png|jpeg|gif|webp)$/.exec(mime)?.[1]?.replace('jpeg', 'jpg') ?? (/\.(\w+)$/.exec(name)?.[1] ?? 'png');
  const p = (n: number) => String(n).padStart(2, '0');
  return `pasted-${p(now.getHours())}${p(now.getMinutes())}${p(now.getSeconds())}.${ext}`;
}

export interface Incoming { name: string; size: number }
export type Rejection = 'too-many' | 'too-big' | 'total';
/** Which of the incoming files fit next to the ones already attached (a file with the same name replaces that one). */
export function admit(current: Incoming[], incoming: Incoming[]): { accepted: number[]; rejected: { name: string; reason: Rejection }[] } {
  let list = [...current];
  const accepted: number[] = []; const rejected: { name: string; reason: Rejection }[] = [];
  incoming.forEach((f, i) => {
    const rest = list.filter((x) => x.name !== f.name);
    if (f.size > MAX_FILE_BYTES) rejected.push({ name: f.name, reason: 'too-big' });
    else if (rest.length >= MAX_FILES) rejected.push({ name: f.name, reason: 'too-many' });
    else if (rest.reduce((n, x) => n + x.size, 0) + f.size > MAX_TOTAL_BYTES) rejected.push({ name: f.name, reason: 'total' });
    else { accepted.push(i); list = [...rest, f]; }
  });
  return { accepted, rejected };
}

/** What the model will get of a file, known before it's sent ("not-seen" only comes back with the reply). */
export function noteOf(f: Pick<ChatFile, 'kind' | 'truncated'> & { note?: FileNote }): FileNote | undefined {
  return f.note ?? (f.truncated ? 'truncated' : f.kind === 'pdf' || f.kind === 'file' ? 'not-read' : undefined);
}

/** The badge on a chip: the file's extension (PNG, LOG…). */
export const badge = (name: string) => (/\.([a-z0-9]{1,4})$/i.exec(name)?.[1] ?? '').toUpperCase();
export const fileSize = (n: number) => (n >= 1024 * 1024 ? `${(n / (1024 * 1024)).toFixed(1).replace(/\.0$/, '')} MB` : n >= 1024 ? `${Math.ceil(n / 1024)} KB` : `${n} B`);

/* ───────── In the browser ───────── */

const base64 = (b: Blob) => new Promise<string>((ok, fail) => {
  const r = new FileReader();
  r.onload = () => ok(String(r.result).replace(/^data:[^,]*,/, '')); r.onerror = () => fail(r.error);
  r.readAsDataURL(b);
});

/** An image as the model gets it: as it is when small enough, else scaled down to MAX_SIDE (JPEG, or PNG for a small one). */
async function imageData(f: File, mime: string): Promise<{ data: string; mime: string }> {
  const bmp = await createImageBitmap(f);
  try {
    const big = Math.max(bmp.width, bmp.height);
    if (big <= MAX_SIDE && f.size <= KEEP_BYTES) return { data: await base64(f), mime };
    const k = Math.min(1, MAX_SIDE / big);
    const c = document.createElement('canvas'); c.width = Math.round(bmp.width * k); c.height = Math.round(bmp.height * k);
    const g = c.getContext('2d')!;
    g.fillStyle = '#fff'; g.fillRect(0, 0, c.width, c.height); // JPEG has no transparency
    g.drawImage(bmp, 0, 0, c.width, c.height);
    const out = await new Promise<Blob | null>((ok) => c.toBlob(ok, 'image/jpeg', 0.85));
    if (!out) throw new Error('scale');
    return { data: await base64(out), mime: 'image/jpeg' };
  } finally { bmp.close(); }
}

/** Read one file for the chat; null when it can't be read. */
export async function readChatFile(f: File, name = f.name): Promise<ChatFile | null> {
  const mime = (f.type || '').toLowerCase();
  const kind = kindOf(name, mime);
  if (kind === 'text') {
    const raw = await f.text().catch(() => null);
    if (raw === null) return null;
    // a "text" file full of zero bytes is really a binary one: attached by name
    if (raw.includes('\u0000')) return { name, kind: 'file', size: f.size, mime: mime || undefined };
    const c = clip(raw);
    return { name, kind, size: f.size, mime: mime || undefined, text: c.text, ...(c.truncated ? { truncated: true } : {}) };
  }
  if (kind === 'image') {
    const img = await imageData(f, IMAGE_TYPES.includes(mime) ? mime : 'image/png').catch(() => null);
    // an image the web view can't decode goes by name, like any other file
    return img ? { name, kind, size: f.size, ...img } : { name, kind: 'file', size: f.size, mime: mime || undefined };
  }
  return { name, kind, size: f.size, mime: mime || undefined };
}
