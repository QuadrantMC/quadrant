/** @format */

import { IMod, LocalMod, ModSource, ModType } from "./intefaces";

/**
 * The card for a file uploaded to Quadrant. No provider describes it, so the
 * card is built from the manifest entry alone.
 */
export function uploadedModCard(
  mod: LocalMod,
  modpack: string,
  deleteable: boolean,
): IMod {
  return {
    name: mod.name || mod.id,
    id: mod.id,
    downloadCount: 0,
    version: "",
    dateModified: "",
    modType: ModType.Mod,
    source: ModSource.Quadrant,
    slug: "",
    thumbnailUrls: [],
    url: "",
    description: "",
    license: "",
    modIconUrl: "",
    downloadable: false,
    showPreviousVersion: false,
    newVersion: null,
    deleteable,
    autoinstallable: false,
    selectable: false,
    modpack,
    selectUrl: null,
  };
}
