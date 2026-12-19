/** @format */

import { describe, expect, it } from "vitest";
import {
  filterIdentifiedMods,
  filterMods,
  matchesModSearch,
  tokenizeModQuery,
} from "./modpackModSearch";
import {
  FetchedIdentifiedMod,
  IMod,
  ModSource,
  ModType,
} from "./intefaces";

function makeMod(overrides: Partial<IMod> = {}): IMod {
  return {
    name: "Sodium",
    id: "AANobbMI",
    downloadCount: 1000,
    version: "0.5.11",
    dateModified: "",
    modType: ModType.Mod,
    source: ModSource.Modrinth,
    slug: "sodium",
    thumbnailUrls: [],
    url: "https://modrinth.com/mod/sodium",
    description: "Modern rendering engine for Minecraft",
    license: "LGPL-3.0",
    modIconUrl: "",
    downloadable: false,
    showPreviousVersion: false,
    newVersion: null,
    deleteable: true,
    autoinstallable: false,
    selectable: false,
    modpack: "Pack",
    selectUrl: null,
    ...overrides,
  };
}

describe("tokenizeModQuery", () => {
  it("returns an empty list for blank queries", () => {
    expect(tokenizeModQuery("")).toEqual([]);
    expect(tokenizeModQuery("   \t\n  ")).toEqual([]);
  });

  it("splits and lowercases whitespace-separated tokens", () => {
    expect(tokenizeModQuery("  Sodium   Render ")).toEqual([
      "sodium",
      "render",
    ]);
  });
});

describe("filterMods", () => {
  const sodium = makeMod();
  const iris = makeMod({
    name: "Iris Shaders",
    id: "YL57xq9U",
    slug: "iris",
    description: "A modern shaders mod for Minecraft intended to be compatible with Sodium",
    source: ModSource.Modrinth,
  });
  const jei = makeMod({
    name: "Just Enough Items (JEI)",
    id: "238222",
    slug: "jei",
    description: "View Items and Recipes",
    source: ModSource.CurseForge,
  });

  it("returns all mods in original order when the query is blank", () => {
    expect(filterMods([sodium, iris, jei], "   ")).toEqual([sodium, iris, jei]);
  });

  it("matches by name, slug, description, and id case-insensitively", () => {
    expect(filterMods([sodium, iris, jei], "JEI")).toEqual([jei]);
    expect(filterMods([sodium, iris, jei], "RECIPES")).toEqual([jei]);
    expect(filterMods([sodium, iris, jei], "aanobbmi")).toEqual([sodium]);
    expect(filterMods([sodium, iris, jei], "238222")).toEqual([jei]);
    expect(filterMods([sodium, iris, jei], "iris")).toEqual([iris]);
  });

  it("requires every whitespace-separated token to match at least one field", () => {
    // Both Sodium and Iris mention "sodium", only Iris mentions "shaders"
    expect(filterMods([sodium, iris, jei], "sodium shaders")).toEqual([iris]);
    // Multi-word across name and description
    expect(filterMods([sodium, iris, jei], "just recipes")).toEqual([jei]);
    // Unmatched second token excludes the mod
    expect(filterMods([sodium, iris, jei], "sodium backpacks")).toEqual([]);
  });

  it("does not match provider source names like modrinth or curseforge", () => {
    expect(filterMods([sodium, iris, jei], "modrinth")).toEqual([]);
    expect(filterMods([sodium, iris, jei], "curseforge")).toEqual([]);
  });

  it("does not match an uploaded mod by its hash", () => {
    const uploaded = makeMod({
      name: "Custom.jar",
      id: "ab12".repeat(32),
      source: ModSource.Quadrant,
      slug: "",
      description: "",
    });
    expect(filterMods([uploaded], "ab12")).toEqual([]);
    expect(filterMods([uploaded], "custom")).toEqual([uploaded]);
  });

  it("matchesModSearch handles empty tokens", () => {
    expect(matchesModSearch(sodium, [])).toBe(true);
  });
});

describe("filterIdentifiedMods", () => {
  const items: FetchedIdentifiedMod[] = [
    {
      fileName: "lithium-fabric-0.12.7.jar",
      proposedMods: [
        makeMod({
          name: "Lithium",
          id: "gvQqBUqZ",
          slug: "lithium",
          description: "General-purpose optimization mod",
        }),
      ],
    },
    {
      fileName: "unknown-pack-helper.jar",
      proposedMods: [
        makeMod({
          name: "Mod Menu",
          id: "mOgUt4GM",
          slug: "modmenu",
          description: "Adds a mod menu to view installed mods",
        }),
      ],
    },
  ];

  it("matches against the jar filename as well as proposed mod metadata", () => {
    expect(filterIdentifiedMods(items, "0.12.7")).toEqual([items[0]]);
    expect(filterIdentifiedMods(items, "modmenu")).toEqual([items[1]]);
    expect(filterIdentifiedMods(items, "helper menu")).toEqual([items[1]]);
    expect(filterIdentifiedMods(items, "nonexistent")).toEqual([]);
  });
});
