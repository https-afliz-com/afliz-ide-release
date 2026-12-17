import crypto from 'node:crypto';
/** A signed document: base64url(JSON) "." base64url(Ed25519 signature of that first part) — what the gateway verifies. */
export interface SignedDoc { v: 1; kind: 'afliz-business' | 'license'; sub: string; iat: number; exp: number; scopes?: string[]; plan?: string; features?: string[]; email?: string; device?: string }
export function signDoc(doc: SignedDoc, privateKeyPem: string): string {
  const body = Buffer.from(JSON.stringify(doc)).toString('base64url');
  return `${body}.${crypto.sign(null, Buffer.from(body), crypto.createPrivateKey(privateKeyPem)).toString('base64url')}`;
}
/** The same check the gateway makes (for documents the licence service signs). */
export function verifyDoc(token: string | null | undefined, keys: { kinds: string[]; pem: string }[], now = Date.now()): { ok: true; doc: SignedDoc } | { ok: false; reason: string } {
  const [body, sig] = (token ?? '').trim().split('.');
  if (!body || !sig) return { ok: false, reason: 'no signature' };
  let doc: SignedDoc; try { doc = JSON.parse(Buffer.from(body, 'base64url').toString('utf8')); } catch { return { ok: false, reason: 'unreadable' }; }
  const signed = keys.some((k) => { try { return k.kinds.includes(doc.kind) && crypto.verify(null, Buffer.from(body), crypto.createPublicKey(k.pem), Buffer.from(sig, 'base64url')); } catch { return false; } });
  if (!signed) return { ok: false, reason: "the signature is not Afliz's" };
  if (doc.v !== 1) return { ok: false, reason: 'unknown version' };
  if (doc.exp * 1000 < now) return { ok: false, reason: `expired on ${new Date(doc.exp * 1000).toISOString().slice(0, 10)}` };
  return { ok: true, doc };
}

/** A test signing key: the gateway trusts it outside production builds (KOY_TEST_PUBLIC_KEY). */
const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
process.env.KOY_TEST_PUBLIC_KEY = publicKey.export({ type: 'spki', format: 'pem' }).toString();
const pem = privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
const now = () => Math.floor(Date.now() / 1000);
/** An Afliz business signature for these scopes (research, analytics, developer). */
export const aflizSignature = (scopes: string[], days = 30) => signDoc({ v: 1, kind: 'afliz-business', sub: 'test', iat: now(), exp: now() + days * 86400, scopes }, pem);
/** A licence for these features. */
export const license = (o: Partial<SignedDoc> = {}) => signDoc({ v: 1, kind: 'license', sub: 'uid-1', email: 'a@b.c', plan: 'pro', iat: now(), exp: now() + 30 * 86400, features: ['subagents', 'access-tokens', 'multi-folder'], ...o }, pem);
/** Sign with a key Afliz doesn't own. */
export const forged = (doc: SignedDoc) => signDoc(doc, crypto.generateKeyPairSync('ed25519').privateKey.export({ type: 'pkcs8', format: 'pem' }).toString());
