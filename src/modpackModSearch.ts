/** @format */

import { type FetchedIdentifiedMod, type IMod, ModSource } from "./intefaces";

type SearchableMod = Partial<
  Pick<IMod, "name" | "slug" | "description" | "id" | "source">
>;

/** Splits a user query into normalized lowercase search tokens. */
export function tokenizeModQuery(query: string): string[] {
  const trimmed = query.trim().toLowerCase();
  return trimmed ? trimmed.split(/\s+/) : [];
}

/**
 * Returns whether every query token matches at least one searchable field of
 * `mod` (name, slug, description, or id). Deliberately excludes `source` so
 * queries like "mod" or "forge" don't match every Modrinth or CurseForge mod.
 * An uploaded mod's id is its file's hash, which no one searches for.
 */
export function matchesModSearch(
  mod: SearchableMod,
  tokens: readonly string[],
): boolean {
  if (tokens.length === 0) {
    return true;
  }
  const fields = [
    (mod.name ?? "").toLowerCase(),
    (mod.slug ?? "").toLowerCase(),
    (mod.description ?? "").toLowerCase(),
    mod.source === ModSource.Quadrant ? "" : (mod.id ?? "").toLowerCase(),
  ];
  return tokens.every((token) =>
    fields.some((field) => field.includes(token)),
  );
}

/** Filters a list of mods by `query`, preserving their original order. */
export function filterMods<T extends SearchableMod>(mods: readonly T[], query: string): T[] {
  const tokens = tokenizeModQuery(query);
  if (tokens.length === 0) {
    return [...mods];
  }
  return mods.filter((mod) => matchesModSearch(mod, tokens));
}

/**
 * Filters identified unknown mod groups by matching every token against the
 * unknown file's name or any of its proposed mods' searchable fields.
 */
export function filterIdentifiedMods(
  items: readonly FetchedIdentifiedMod[],
  query: string,
): FetchedIdentifiedMod[] {
  const tokens = tokenizeModQuery(query);
  if (tokens.length === 0) {
    return [...items];
  }
  return items.filter((item) => {
    const fileName = item.fileName.toLowerCase();
    return tokens.every(
      (token) =>
        fileName.includes(token) ||
        item.proposedMods.some((mod) => matchesModSearch(mod, [token])),
    );
  });
}
