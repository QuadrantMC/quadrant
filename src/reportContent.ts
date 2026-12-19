/** @format */

import { ModSource, type InstalledModpack } from "./intefaces";

export const REPORT_EMAIL = "report@usequadrant.dev";

/** Where the pack was opened from, so it can be found on the server. */
export interface PackOrigin {
  shareCode?: string;
  syncId?: string;
}

/** Windows cuts off or refuses a longer link. Quadrant-Native uses the same limit. */
const MAX_LINK_LENGTH = 1800;

/**
 * A draft email that names a pack and the uploaded files in it. The text is
 * English in every language, because Quadrant's staff read it.
 */
export function reportLink(
  modpack: InstalledModpack,
  origin: PackOrigin,
): string {
  // Cut between characters: half an emoji can't be put in a link.
  const name = Array.from(modpack.name).slice(0, 100).join("");
  const lines = [
    "Describe the problem here.",
    "",
    "",
    "---",
    `Modpack: ${name} (${modpack.modLoader}, ${modpack.version})`,
  ];
  if (origin.shareCode) lines.push(`Share code: ${origin.shareCode}`);
  if (origin.syncId) lines.push(`Quadrant Sync ID: ${origin.syncId}`);
  const link = (body: string[]) =>
    `mailto:${REPORT_EMAIL}?subject=${encodeURIComponent("Content report")}` +
    `&body=${encodeURIComponent(body.join("\r\n"))}`;

  const uploads = modpack.mods.filter((mod) => mod.source === ModSource.Quadrant);
  let shown = lines;
  for (const [index, mod] of uploads.entries()) {
    const next = [
      ...(index === 0 ? [...lines, "Uploaded files:"] : shown),
      mod.downloadUrl,
    ];
    if (link(next).length > MAX_LINK_LENGTH) break;
    shown = next;
  }
  return link(shown);
}
