import type { RoutingProfileKey } from './schemas';

export const API_PREFIX = '/api/v1';
export const SCHEMA_VERSION = 1;

/** Rail destinations (PRD §2.1). Settings is a top-bar action, never a rail destination. */
export const RAIL_DESTINATIONS = ['explorer', 'scm', 'agents', 'tasks', 'robotics', 'connections'] as const;
export type RailKey = typeof RAIL_DESTINATIONS[number];

export const PROFILE_LABELS: Record<RoutingProfileKey, string> = {
  auto: 'Auto', performance: 'Performance', reliable: 'Reliable',
  fast: 'Fast', balanced: 'Balanced', 'private-local': 'Private / local', 'review-only': 'Review-only',
};
/** The routing choices offered in the app, in order, with what each one means. */
export const PROFILE_CHOICES: { key: RoutingProfileKey; label: string; hint: string }[] = [
  { key: 'auto', label: 'Auto', hint: 'KOY decides for you' },
  { key: 'performance', label: 'Performance', hint: 'the best results' },
  { key: 'reliable', label: 'Reliable', hint: 'the lowest cost' },
];
/** Older profiles shown in a menu as the choice they behave closest to. */
export const PROFILE_CHOICE_OF: Record<RoutingProfileKey, RoutingProfileKey> = {
  auto: 'auto', performance: 'performance', reliable: 'reliable', balanced: 'performance', 'review-only': 'performance', fast: 'reliable', 'private-local': 'reliable',
};

/** Request headers every command carries (PRD §6). */
export const HEADERS = {
  requestId: 'x-request-id', projectId: 'x-koy-project-id', actorId: 'x-koy-actor-id', schemaVersion: 'x-koy-schema-version',
  /** Which client is calling: "cli" for the afliz CLI (the Analytics agent answers only there, with the Afliz signature). */
  client: 'x-koy-client',
} as const;
