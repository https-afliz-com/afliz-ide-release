/** What a key may sign: Afliz business signatures (Afliz developers' computers) and/or paid licences. */
export type AflizSignedKind = 'afliz-business' | 'license';
export interface AflizKey { kinds: AflizSignedKind[]; pem: string }

/**
 * Afliz's public signing keys (Ed25519). KOY accepts a signature only from a key allowed to sign that kind of document.
 * The private keys never leave Afliz (`node scripts/afliz-signature.mjs keygen [--license-key]`, in ~/.afliz/signing/):
 *  - the signing key — Afliz business signatures, and licences signed by hand — stays on the Afliz developer's computer;
 *  - the licence key — licences only — is the licence service's (Firebase secret AFLIZ_LICENSE_KEY), so a leak there
 *    can't unlock Afliz's internal agents.
 * To rotate: add the new key here first, ship, then sign with it.
 */
export const AFLIZ_KEYS: readonly AflizKey[] = [
  { kinds: ['afliz-business', 'license'], pem: `-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAxokP9KT9lbnzgOco1DZMTMKfgxvhEwOPuMDXcgY2JC0=
-----END PUBLIC KEY-----` },
  { kinds: ['license'], pem: `-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAbIG7RiTvWnPqmC42ahGk5oDAh/7sbzOnSU9G8NYprVI=
-----END PUBLIC KEY-----` },
];
