/** @format */

import { beforeEach, expect, it, vi } from "vitest";
import { act, render, screen, waitFor } from "@testing-library/react";
import { type LocalModpack, ModLoader, ModSource } from "../../../intefaces";

const getModpacks = vi.fn();
let onChange: () => void = () => {};

vi.mock("../../../tools", () => ({
  getModpacks: (...a: unknown[]) => getModpacks(...a),
  getMinecraftFolder: async () => "/mc",
}));
vi.mock("../../../modpackWatch", () => ({
  watchModpacks: async (_folder: string, changed: () => void) => {
    onChange = changed;
    return () => {};
  },
}));
vi.mock("../../shared/Pages/ModpackView", () => ({
  default: ({ name, mods }: LocalModpack) => (
    <p>
      {name}: {mods.map((mod) => mod.id).join(", ")}
    </p>
  ),
}));

import ModpackDetails from "./ModpackDetails";

const pack = (name: string, ...ids: string[]): LocalModpack => ({
  name,
  version: "1.20.1",
  modLoader: ModLoader.Fabric,
  isApplied: name === "Applied",
  lastSynced: 0,
  unknownMods: false,
  mods: ids.map((id) => ({ id, downloadUrl: "", source: ModSource.Modrinth })),
});

beforeEach(() => vi.clearAllMocks());

it("follows the pack it was opened for, and keeps it when it is gone", async () => {
  getModpacks.mockResolvedValue([pack("Applied", "jei"), pack("Mine", "sodium")]);
  render(<ModpackDetails modpack={pack("Mine", "sodium")} />);
  expect(screen.getByText("Mine: sodium")).toBeInTheDocument();
  await waitFor(() => expect(getModpacks).toHaveBeenCalledTimes(1));
  await act(async () => {});

  getModpacks.mockResolvedValue([
    pack("Applied", "jei"),
    pack("Mine", "sodium", "iris"),
  ]);
  await act(async () => onChange());
  expect(screen.getByText("Mine: sodium, iris")).toBeInTheDocument();

  getModpacks.mockResolvedValue([pack("Applied", "jei")]);
  await act(async () => onChange());
  expect(screen.getByText("Mine: sodium, iris")).toBeInTheDocument();
});
