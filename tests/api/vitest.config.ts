import { defineConfig } from 'vitest/config';

/** The API tests run against the Rust gateway binary (build it first: `cargo build -p koy-gateway`). */
export default defineConfig({
  test: {
    // Tests never use this computer's Afliz signature (~/.afliz/signature); the ones about it set their own.
    env: { AFLIZ_SIGNATURE: '' },
    testTimeout: 30_000,
    hookTimeout: 60_000,
  },
});
