/** @format */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  ContentContext,
  ModLoader,
  ModSource,
  type IMod,
  type InstalledModpack,
} from "../../../intefaces";

const getMod = vi.fn();
const installModpack = vi.fn();
const getModpacks = vi.fn();
const openIn = vi.fn();
const back = vi.fn();

vi.mock("../../../tools", () => ({
  getMod: (...args: unknown[]) => getMod(...args),
  installModpack: (...args: unknown[]) => installModpack(...args),
  getModpacks: (...args: unknown[]) => getModpacks(...args),
  openIn: (...args: unknown[]) => openIn(...args),
}));
vi.mock("../../../desktop", () => ({
  invoke: vi.fn(),
  listen: async () => () => {},
}));
vi.mock("../../shared/Mod", () => ({
  default: ({ mod }: { mod: IMod }) => <div>{mod.name}</div>,
}));

import SharedModpackView from "./SharedModpackView";

const pack: InstalledModpack = {
  name: "Shared pack",
  version: "1.21",
  modLoader: ModLoader.Fabric,
  mods: ["sodium", "iris"].map((id) => ({
    id,
    downloadUrl: "",
    source: ModSource.Modrinth,
    sha512: "a".repeat(128),
  })),
};

function deferredMod() {
  let resolve!: (mod: Partial<IMod>) => void;
  const promise = new Promise<Partial<IMod>>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

beforeEach(() => {
  vi.resetAllMocks();
  getModpacks.mockResolvedValue([]);
});

describe("SharedModpackView", () => {
  it("shows the pack immediately and reveals each mod while the rest load", async () => {
    const first = deferredMod();
    const second = deferredMod();
    getMod
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    render(<SharedModpackView modpack={pack} />);

    const heading = screen.getByRole("heading", { name: /Shared pack/ });
    expect(heading).toBeVisible();
    expect(screen.getByRole("status")).toBeVisible();
    const download = within(heading.closest("section")!).getByRole("button", {
      name: "Download",
    });
    expect(download).toBeVisible();
    await userEvent.click(download);
    expect(installModpack).toHaveBeenCalledWith(pack);

    await act(async () => first.resolve({ id: "sodium", name: "Sodium" }));
    expect(screen.getByText("Sodium")).toBeVisible();
    expect(screen.getByRole("status")).toBeVisible();

    await act(async () => second.resolve({ id: "iris", name: "Iris" }));
    expect(screen.getByText("Iris")).toBeVisible();
    expect(screen.queryByRole("status")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(installModpack).toHaveBeenCalledWith(pack);
  });

  it("allows cancelling while metadata is still loading", async () => {
    getMod.mockReturnValue(new Promise(() => {}));
    render(
      <ContentContext.Provider
        value={{
          back,
          changeContent: vi.fn(),
          setSnackbar: vi.fn(),
          setSnackbarNoState: vi.fn(),
        }}
      >
        <SharedModpackView modpack={pack} />
      </ContentContext.Provider>,
    );
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(back).toHaveBeenCalledOnce();
  });

  it("opens a report that names the share code, and shows the address", async () => {
    getMod.mockReturnValue(new Promise(() => {}));
    // No email app: the address on screen is all the user has.
    openIn.mockRejectedValue(new Error("no handler"));
    const setSnackbar = vi.fn();
    render(
      <ContentContext.Provider
        value={{
          back,
          changeContent: vi.fn(),
          setSnackbar,
          setSnackbarNoState: vi.fn(),
        }}
      >
        <SharedModpackView modpack={pack} shareCode="1234567" />
      </ContentContext.Provider>,
    );
    await userEvent.click(screen.getByRole("button", { name: "Report" }));
    const link = new URL(openIn.mock.calls[0][0]);
    expect(link.protocol).toBe("mailto:");
    expect(link.pathname).toBe("report@usequadrant.dev");
    expect(link.searchParams.get("body")).toContain("Share code: 1234567");
    expect(setSnackbar.mock.calls[0][0].message).toContain(
      "report@usequadrant.dev",
    );
  });

  it("stops fetching the old pack and ignores its response after switching packs", async () => {
    const oldRequest = deferredMod();
    getMod.mockReturnValueOnce(oldRequest.promise);
    const { rerender } = render(<SharedModpackView modpack={pack} />);
    rerender(
      <SharedModpackView modpack={{ ...pack, name: "Empty pack", mods: [] }} />,
    );
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    await act(async () => oldRequest.resolve({ id: "sodium", name: "Sodium" }));
    expect(screen.queryByText("Sodium")).toBeNull();
    expect(getMod).toHaveBeenCalledOnce();
  });

  it("finishes loading and keeps successful cards when a lookup fails", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    getMod
      .mockRejectedValueOnce(new Error("Unavailable"))
      .mockResolvedValueOnce({ id: "iris", name: "Iris" });
    render(<SharedModpackView modpack={pack} />);
    expect(await screen.findByText("Iris")).toBeVisible();
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByRole("button", { name: "Download" })).toBeVisible();
    error.mockRestore();
  });

  describe("when the pack has files Quadrant can't vouch for", () => {
    const risky: InstalledModpack = {
      ...pack,
      mods: [
        {
          id: "old",
          name: "Old Mod",
          downloadUrl: "https://cdn.modrinth.com/old.jar",
          source: ModSource.Modrinth,
        },
        {
          id: "linked",
          name: "Linked Mod",
          downloadUrl: "https://files.example.org/linked.jar",
          source: ModSource.Online,
          sha512: "b".repeat(128),
        },
      ],
    };

    beforeEach(() => {
      getMod.mockReturnValue(new Promise(() => {}));
    });

    it("lists both kinds of mods and the host of the linked one up front", () => {
      render(<SharedModpackView modpack={risky} />);

      const alert = screen.getAllByRole("alert")[0];
      expect(
        within(alert).getByText(/can't verify these files/i),
      ).toBeVisible();
      expect(within(alert).getByText("Old Mod")).toBeVisible();
      expect(
        within(alert).getByText(/not from Modrinth or CurseForge/i),
      ).toBeVisible();
      expect(
        within(alert).getByText("Linked Mod (files.example.org)"),
      ).toBeVisible();
    });

    it("looks up provider mods only and finishes loading without the linked one", async () => {
      getMod.mockResolvedValue({ id: "old", name: "Old Mod card" });
      render(<SharedModpackView modpack={risky} />);
      expect(await screen.findByText("Old Mod card")).toBeVisible();
      expect(getMod).toHaveBeenCalledOnce();
      expect(getMod.mock.calls[0][1]).toBe(ModSource.Modrinth);
      expect(screen.queryByRole("status")).toBeNull();
    });

    it("installs only after the user confirms the warnings", async () => {
      render(<SharedModpackView modpack={risky} />);
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      expect(
        await screen.findByRole("button", { name: "Install anyway" }),
      ).toBeVisible();
      expect(installModpack).not.toHaveBeenCalled();

      await userEvent.click(
        screen.getByRole("button", { name: "Install anyway" }),
      );
      await waitFor(() => expect(installModpack).toHaveBeenCalledWith(risky));
    });

    it("does not install when the warnings are cancelled", async () => {
      render(<SharedModpackView modpack={risky} />);
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      await userEvent.click(
        await screen.findByRole("button", { name: "Cancel" }),
      );
      expect(installModpack).not.toHaveBeenCalled();
    });

    it("shows no warning for a fully hashed provider pack", () => {
      render(<SharedModpackView modpack={pack} />);
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });

  describe("when a local pack already has the name", () => {
    beforeEach(() => {
      getMod.mockReturnValue(new Promise(() => {}));
      getModpacks.mockResolvedValue([
        { name: "shared PACK", version: "1.20.1", mods: [] },
      ]);
    });

    it("asks before replacing it and installs only once confirmed", async () => {
      render(<SharedModpackView modpack={pack} />);
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      expect(await screen.findByText(/already have a modpack/i)).toBeVisible();
      expect(installModpack).not.toHaveBeenCalled();

      await userEvent.click(screen.getByRole("button", { name: "Replace" }));
      await waitFor(() => expect(installModpack).toHaveBeenCalledWith(pack));
    });

    it("leaves the local pack alone when the question is cancelled", async () => {
      render(<SharedModpackView modpack={pack} />);
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      await userEvent.click(
        await screen.findByRole("button", { name: "Cancel" }),
      );
      expect(installModpack).not.toHaveBeenCalled();
    });

    it("installs without asking over a local pack that has no cloud link yet", async () => {
      render(
        <SharedModpackView
          modpack={pack}
          syncTarget={{ syncedAt: 1, modpackId: "id" }}
        />,
      );
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      await waitFor(() => expect(installModpack).toHaveBeenCalledWith(pack));
    });

    it("installs without asking over the local copy of the same cloud pack", async () => {
      getModpacks.mockResolvedValue([
        { name: "Shared pack", version: "1.20.1", mods: [], modpackId: "id" },
      ]);
      render(
        <SharedModpackView
          modpack={pack}
          syncTarget={{ syncedAt: 1, modpackId: "id" }}
        />,
      );
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      await waitFor(() => expect(installModpack).toHaveBeenCalledWith(pack));
    });

    it("asks before replacing a pack linked to a different cloud pack", async () => {
      getModpacks.mockResolvedValue([
        {
          name: "shared PACK",
          version: "1.20.1",
          mods: [],
          modpackId: "mine",
        },
      ]);
      render(
        <SharedModpackView
          modpack={pack}
          syncTarget={{ syncedAt: 1, modpackId: "friends" }}
        />,
      );
      await userEvent.click(screen.getByRole("button", { name: "Download" }));
      expect(await screen.findByText(/already have a modpack/i)).toBeVisible();
      expect(installModpack).not.toHaveBeenCalled();

      await userEvent.click(screen.getByRole("button", { name: "Replace" }));
      await waitFor(() => expect(installModpack).toHaveBeenCalledWith(pack));
    });
  });

  describe("searching mods in a shared modpack", () => {
    it("filters mods as they load and shows an empty state only once loading finishes", async () => {
      const first = deferredMod();
      const second = deferredMod();
      getMod
        .mockReturnValueOnce(first.promise)
        .mockReturnValueOnce(second.promise);
      render(<SharedModpackView modpack={pack} />);

      const search = screen.getByRole("searchbox", {
        name: /search mods in this modpack/i,
      });
      await userEvent.type(search, "iris");

      await act(async () =>
        first.resolve({
          id: "sodium",
          name: "Sodium",
          slug: "sodium",
          description: "Rendering engine",
          source: ModSource.Modrinth,
        }),
      );
      // Still loading the rest, so don't flash the empty state yet.
      expect(screen.queryByText("Sodium")).toBeNull();
      expect(screen.queryByText(/No mods match/i)).toBeNull();

      await act(async () =>
        second.resolve({
          id: "iris",
          name: "Iris Shaders",
          slug: "iris",
          description: "Shader mod",
          source: ModSource.Modrinth,
        }),
      );
      expect(screen.getByText("Iris Shaders")).toBeVisible();
      expect(screen.getByText("1 of 2")).toBeVisible();

      await userEvent.clear(search);
      await userEvent.type(search, "backpacks");
      expect(screen.getByText('No mods match "backpacks"')).toBeVisible();

      await userEvent.click(
        screen.getAllByRole("button", { name: /clear search/i })[1],
      );
      expect(screen.getByText("Sodium")).toBeVisible();
      expect(screen.getByText("Iris Shaders")).toBeVisible();
    });
  });
});
