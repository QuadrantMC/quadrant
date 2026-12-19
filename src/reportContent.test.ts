/** @format */

import { describe, expect, it } from "vitest";
import { ModLoader, ModSource, type InstalledModpack } from "./intefaces";
import { reportLink } from "./reportContent";

const upload = (index: number) => ({
  id: String(index).repeat(128).slice(0, 128),
  source: ModSource.Quadrant,
  downloadUrl: `https://api.usequadrant.dev/api/v3/quadrant/uploads/files/${String(index).repeat(128).slice(0, 128)}/mod-${index}.jar`,
  sha512: "",
});

const pack = (mods: InstalledModpack["mods"]): InstalledModpack => ({
  name: "Моди & more",
  version: "1.21.1",
  modLoader: ModLoader.Fabric,
  mods,
});

const bodyOf = (link: string) => new URL(link).searchParams.get("body") ?? "";

describe("reportLink", () => {
  it("names the pack, where it came from and its uploaded files", () => {
    const modrinth = {
      ...upload(2),
      source: ModSource.Modrinth,
      downloadUrl: "https://cdn.modrinth.com/a.jar",
    };
    const link = reportLink(pack([upload(1), modrinth]), { shareCode: "1234567" });
    expect(link.startsWith("mailto:report@usequadrant.dev?subject=")).toBe(true);
    const body = bodyOf(link);
    expect(body).toContain("Modpack: Моди & more (Fabric, 1.21.1)");
    expect(body).toContain("Share code: 1234567");
    expect(body).toContain(upload(1).downloadUrl);
    expect(body).not.toContain("modrinth");
  });

  it("leaves out files that would make the link too long", () => {
    const link = reportLink(
      pack(Array.from({ length: 9 }, (_, i) => upload(i + 1))),
      { syncId: "sync-1" },
    );
    expect(link.length).toBeLessThanOrEqual(1800);
    const body = bodyOf(link);
    expect(body).toContain("Quadrant Sync ID: sync-1");
    expect(body).toContain("mod-1.jar");
    expect(body).not.toContain("mod-9.jar");
  });

  it("says nothing about uploads when there are none", () => {
    expect(bodyOf(reportLink(pack([]), {}))).not.toContain("Uploaded files");
  });

  it("cuts a long name between characters, never inside an emoji", () => {
    const body = bodyOf(
      reportLink({ ...pack([]), name: "a".repeat(99) + "🎮🎮" }, {}),
    );
    expect(body).toContain(`Modpack: ${"a".repeat(99)}🎮 (Fabric`);
  });
});
