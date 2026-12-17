/** Desktop-only types shared by the desktop shell (Tauri) and the UI (software updates, app info). */

export type UpdateStatus =
  | 'disabled'     // not an installed build, or this kind of install can't self-update (`reason`)
  | 'idle' | 'checking' | 'up-to-date'
  | 'available'    // found; about to download (or blocked: see `storage.enough`)
  | 'downloading' | 'ready' // downloaded — installs on Restart now or on the next quit
  | 'no-space' | 'error';

/** Where updates are downloaded and where the app should live on this OS, with free space. */
export interface UpdateStorage {
  /** Where update downloads are measured for free space (per user, per OS). */
  cacheDir: string;
  /** Free bytes on the cache volume; null when it can't be read. */
  free: number | null;
  /** Bytes needed for the pending update (download + unpacking); null until an update is known. */
  needed: number | null;
  enough: boolean;
  /** Where the running app is installed. */
  installDir: string;
  /** Recommended install location for this OS (self-updates need a writable, per-user place). */
  recommendedDir: string;
  inRecommendedDir: boolean;
  /** One-line advice for this OS. */
  advice: string;
}

/** `stable`: tagged releases only. `beta`: also the nightly pre-releases (built every night from the latest code). */
export type UpdateChannel = 'stable' | 'beta';

export interface UpdateState {
  status: UpdateStatus;
  current: string;
  channel: UpdateChannel;
  next?: { version: string; notes: string; date?: string; size?: number };
  /** 0–100 while downloading. */
  progress?: number;
  error?: string;
  reason?: string;
  lastCheck?: string;
  /** Where a manual download is available (shown when the app can't install the update itself). */
  downloadUrl?: string;
  /** A newer version that is the SAME build you already run (a beta promoted to stable unchanged): nothing to install. */
  sameBuild?: string;
  storage: UpdateStorage;
}

export interface AppInfo {
  version: string;
  /** CHANGELOG.md bundled with this build. */
  changelog: string;
  /** Set on the first launch after an update: the version that was running before. */
  updatedFrom: string | null;
}
