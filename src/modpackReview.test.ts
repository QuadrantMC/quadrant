/** @format */

import { describe, expect, it } from "vitest";
import { ModSource, type LocalMod } from "./intefaces";
import { hasWarnings, reviewMods } from "./modpackReview";

const hash = "a".repeat(128);
function mod(over: Partial<LocalMod>): LocalMod {
  return {
    id: "sodium",
    downloadUrl: "https://cdn.modrinth.com/data/sodium.jar",
    source: ModSource.Modrinth,
    sha512: hash,
    ...over,
  };
}

describe("reviewMods", () => {
  it("has nothing to say about a pack of hashed provider mods", () => {
    const review = reviewMods([mod({}), mod({ id: "iris" })], new Set());

    expect(review).toEqual({ online: [], unverified: [], uploaded: [] });
    expect(hasWarnings(review)).toBe(false);
  });

  it("lists the mods without a hash", () => {
    const review = reviewMods(
      [
        mod({}),
        mod({ id: "lithium", name: "Lithium", sha512: undefined }),
        mod({ id: "iris", sha512: "" }),
      ],
      new Set(),
    );

    expect(review.unverified.map((m) => m.name)).toEqual(["Lithium", "iris"]);
    expect(review.online).toEqual([]);
    expect(hasWarnings(review)).toBe(true);
  });

  it("lists Online mods with the host they download from", () => {
    const review = reviewMods(
      [
        mod({
          id: "custom",
          slug: "custom-mod",
          source: ModSource.Online,
          downloadUrl: "https://files.example.org/a/custom.jar",
        }),
      ],
      new Set(),
    );

    expect(review.online).toEqual([
      { name: "custom-mod", host: "files.example.org" },
    ]);
    expect(review.unverified).toHaveLength(0);
  });

  it("puts an unhashed Online mod in both lists and survives a bad link", () => {
    const review = reviewMods(
      [
        mod({
          id: "odd",
          source: ModSource.Online,
          downloadUrl: "not a link",
          sha512: undefined,
        }),
      ],
      new Set(),
    );

    expect(review.online).toEqual([{ name: "odd", host: "" }]);
    expect(review.unverified).toEqual([{ name: "odd", host: "" }]);
  });

  it("names uploaded files unless this account uploaded them", () => {
    const uploaded = (id: string, name: string) =>
      mod({
        id,
        name,
        source: ModSource.Quadrant,
        sha512: id,
        downloadUrl: `https://api.usequadrant.dev/api/v3/quadrant/uploads/files/${id}/${name}`,
      });
    const pack = [
      uploaded("mine", "Mine.jar"),
      uploaded("theirs", "Theirs.jar"),
    ];

    const signedIn = reviewMods(pack, new Set(["mine"]));
    expect(signedIn.uploaded.map((m) => m.name)).toEqual(["Theirs.jar"]);
    expect(hasWarnings(signedIn)).toBe(true);

    const disguised = { ...uploaded("mine", "Fake.jar"), sha512: "theirs" };
    expect(
      reviewMods([disguised], new Set(["mine"])).uploaded.map((m) => m.name),
    ).toEqual(["Fake.jar"]);

    const signedOut = reviewMods(pack, new Set());
    expect(signedOut.uploaded.map((m) => m.name)).toEqual([
      "Mine.jar",
      "Theirs.jar",
    ]);

    expect(
      hasWarnings(
        reviewMods([uploaded("mine", "Mine.jar")], new Set(["mine"])),
      ),
    ).toBe(false);
  });
});
