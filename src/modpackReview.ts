/** @format */

import { LocalMod, ModSource } from "./intefaces";

export interface ReviewedMod {
  name: string;
  /** Host the file downloads from; empty when the link doesn't parse. */
  host: string;
}

export interface ModpackReview {
  /** Mods that download from an arbitrary link, not a provider's CDN. */
  online: ReviewedMod[];
  /** Mods Quadrant has no file hash for, so it can't verify their files. */
  unverified: ReviewedMod[];
  /** Files someone other than this account uploaded to Quadrant. */
  uploaded: ReviewedMod[];
}

function reviewed(mod: LocalMod): ReviewedMod {
  let host = "";
  try {
    host = new URL(mod.downloadUrl).host;
  } catch {
    // A malformed link is shown without a host.
  }
  return { name: mod.name || mod.slug || mod.id, host };
}

/**
 * Sorts out the mods of a pack that deserve a warning before it is installed.
 * An Online mod without a hash is in both lists. `ownUploads` holds the
 * SHA-512s of the signed-in account's uploads, which need no warning. The
 * same rule as `quadrant_core::modpacks::review::review_incoming_mods` with nothing
 * installed yet.
 */
export function reviewMods(
  mods: LocalMod[],
  ownUploads: ReadonlySet<string>,
): ModpackReview {
  return {
    online: mods.filter((mod) => mod.source === ModSource.Online).map(reviewed),
    unverified: mods.filter((mod) => !mod.sha512).map(reviewed),
    uploaded: mods
      .filter(
        // By the hash the download is checked against, not an id a shared
        // pack could copy from one of this account's uploads.
        (mod) =>
          mod.source === ModSource.Quadrant &&
          !(mod.sha512 && ownUploads.has(mod.sha512)),
      )
      .map(reviewed),
  };
}

export function hasUploadedMods(mods: LocalMod[]): boolean {
  return mods.some((mod) => mod.source === ModSource.Quadrant);
}

export function hasWarnings(review: ModpackReview): boolean {
  return (
    review.online.length > 0 ||
    review.unverified.length > 0 ||
    review.uploaded.length > 0
  );
}
