/** @format */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  ContentContext,
  IMod,
  ModLoader,
  ModSource,
  ModType,
} from "../../../intefaces";

const getMod = vi.fn();
const identifyUnknownMods = vi.fn();
const getModUpdate = vi.fn();
const getAccountInfo = vi.fn();

vi.mock("../../../tools", () => ({
  getMod: (...a: unknown[]) => getMod(...a),
  getModUpdate: (...a: unknown[]) => getModUpdate(...a),
  identifyUnknownMods: (...a: unknown[]) => identifyUnknownMods(...a),
  getAccountInfo: (...a: unknown[]) => getAccountInfo(...a),
}));

vi.mock("../../../desktop", () => ({
  listen: async () => () => {},
}));

// The upload panel has its own test; here only whether it is offered matters.
vi.mock("../UnknownModUploads", () => ({
  default: ({ modpack }: { modpack: string }) => (
    <div data-testid="upload-panel">{modpack}</div>
  ),
}));

// The Mod card pulls in the desktop store and install flow; a marker is enough
// to prove which mods were resolved.
vi.mock("../Mod", () => ({
  default: ({ mod }: { mod: IMod }) => <div data-testid="mod">{mod.name}</div>,
}));

import ModpackView from "./ModpackView";

function fetched(id: string): IMod {
  return {
    name: id,
    id,
    downloadCount: 0,
    version: "1.0",
    dateModified: "",
    modType: ModType.Mod,
    source: ModSource.Modrinth,
    slug: id,
    thumbnailUrls: [],
    url: "",
    description: "",
    license: "",
    modIconUrl: "",
    downloadable: false,
    showPreviousVersion: false,
    newVersion: null,
    deleteable: true,
    autoinstallable: false,
    selectable: false,
    modpack: "Pack",
    selectUrl: null,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  getMod.mockImplementation(async (args: { id: string }) => fetched(args.id));
  identifyUnknownMods.mockResolvedValue([]);
  // Signed out unless a test signs in.
  getAccountInfo.mockRejectedValue(new Error("errorSignedOut"));
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("ModpackView", () => {
  it("resolves each installed mod exactly once on mount", async () => {
    render(
      <ModpackView
        name="Pack"
        version="1.20.1"
        modLoader={ModLoader.Fabric}
        isApplied={false}
        lastSynced={0}
        unknownMods={false}
        mods={[
          { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
          { id: "lithium", downloadUrl: "", source: ModSource.Modrinth },
        ]}
      />,
    );

    await waitFor(() => expect(getMod).toHaveBeenCalledTimes(2));
    // Let any duplicate mount effect settle before asserting the final count.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(getMod).toHaveBeenCalledTimes(2);
    expect(getMod.mock.calls.map((call) => call[0].id).sort()).toEqual([
      "lithium",
      "sodium",
    ]);
  });
  it("caps concurrent provider requests and does not refetch when Identify is toggled", async () => {
    let running = 0;
    let peak = 0;
    getMod.mockImplementation(async (args: { id: string }) => {
      running++;
      peak = Math.max(peak, running);
      await new Promise((resolve) => setTimeout(resolve, 5));
      running--;
      return fetched(args.id);
    });
    const mods = Array.from({ length: 20 }, (_, i) => ({
      id: `mod${i}`,
      downloadUrl: "",
      source: ModSource.Modrinth,
    }));
    render(
      <ModpackView
        name="Pack"
        version="1.20.1"
        modLoader={ModLoader.Fabric}
        isApplied={false}
        lastSynced={0}
        unknownMods={true}
        mods={mods}
      />,
    );
    await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(20));
    expect(peak).toBeLessThanOrEqual(6);
    expect(getMod).toHaveBeenCalledTimes(20);

    await userEvent.click(screen.getByRole("button", { name: /identify/i }));
    await userEvent.click(screen.getByRole("button", { name: /identify/i }));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(getMod).toHaveBeenCalledTimes(20);
    expect(screen.getAllByTestId("mod")).toHaveLength(20);
  });

  it("explains an unreadable manifest and offers no update check", async () => {
    render(
      <ModpackView
        name="Pack"
        version="-"
        modLoader={ModLoader.Unknown}
        isApplied={false}
        lastSynced={0}
        unknownMods={true}
        mods={[]}
        manifestError="expected value at line 1"
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent(
      "expected value at line 1",
    );
    expect(screen.getByRole("button", { name: /update/i })).toBeDisabled();
  });

  it("lets the user hide the update view while the checks still run", async () => {
    let finishCheck!: () => void;
    getModUpdate.mockReturnValue(
      new Promise((resolve) => {
        finishCheck = () => resolve(null);
      }),
    );
    render(
      <ModpackView
        name="Pack"
        version="1.20.1"
        modLoader={ModLoader.Fabric}
        isApplied={false}
        lastSynced={0}
        unknownMods={false}
        mods={[{ id: "sodium", downloadUrl: "", source: ModSource.Modrinth }]}
      />,
    );
    await screen.findByTestId("mod");

    const button = screen.getByRole("button", { name: /update/i });
    await userEvent.click(button);
    await waitFor(() => expect(getModUpdate).toHaveBeenCalled());

    expect(button).toBeEnabled();
    finishCheck();
  });

  it("offers a back button that uses the live content context", async () => {
    const staleBack = vi.fn();
    const back = vi.fn();
    const pack = {
      name: "Pack",
      version: "1.20.1",
      modLoader: ModLoader.Fabric,
      isApplied: false,
      lastSynced: 0,
      unknownMods: false,
      mods: [],
    };
    const withContext = (view: React.ReactNode, goBack = back) => (
      <ContentContext.Provider
        value={{
          back: goBack,
          changeContent: vi.fn(),
          setSnackbar: vi.fn(),
          setSnackbarNoState: vi.fn(),
        }}
      >
        {view}
      </ContentContext.Provider>
    );
    const { rerender } = render(
      withContext(<ModpackView {...pack} />, staleBack),
    );
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();

    rerender(withContext(<ModpackView {...pack} showBack />));
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(back).toHaveBeenCalledTimes(1);
    expect(staleBack).not.toHaveBeenCalled();
  });

  describe("when the pack it shows changes", () => {
    const base = {
      version: "1.20.1",
      modLoader: ModLoader.Fabric,
      isApplied: false,
      lastSynced: 0,
      unknownMods: false,
    };
    const mod = (id: string) => ({
      id,
      downloadUrl: "",
      source: ModSource.Modrinth,
    });

    it("loads the cards of the new pack, not the old one", async () => {
      const { rerender } = render(
        <ModpackView {...base} name="Old" mods={[mod("sodium")]} />,
      );
      expect(await screen.findByText("sodium")).toBeInTheDocument();

      rerender(<ModpackView {...base} name="New" mods={[mod("iris")]} />);

      expect(await screen.findByText("iris")).toBeInTheDocument();
      await waitFor(() =>
        expect(screen.queryByText("sodium")).not.toBeInTheDocument(),
      );
      expect(getMod.mock.calls[getMod.mock.calls.length - 1][0]).toMatchObject({
        id: "iris",
        modpack: "New",
      });
    });

    it("refetches when a mod leaves the pack but not when the list is re-read unchanged", async () => {
      const { rerender } = render(
        <ModpackView
          {...base}
          name="Pack"
          mods={[mod("sodium"), mod("iris")]}
        />,
      );
      await waitFor(() => expect(getMod).toHaveBeenCalledTimes(2));

      rerender(
        <ModpackView
          {...base}
          name="Pack"
          mods={[mod("sodium"), mod("iris")]}
        />,
      );
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 20));
      });
      expect(getMod).toHaveBeenCalledTimes(2);

      rerender(<ModpackView {...base} name="Pack" mods={[mod("sodium")]} />);
      await waitFor(() => expect(getMod).toHaveBeenCalledTimes(3));
      await waitFor(() =>
        expect(screen.queryByText("iris")).not.toBeInTheDocument(),
      );
    });

    it("ignores a slow response for the pack it was showing before", async () => {
      let resolveOld!: (value: IMod) => void;
      getMod.mockImplementationOnce(
        () =>
          new Promise<IMod>((resolve) => {
            resolveOld = resolve;
          }),
      );
      const { rerender } = render(
        <ModpackView {...base} name="Old" mods={[mod("sodium")]} />,
      );
      await waitFor(() => expect(getMod).toHaveBeenCalledTimes(1));

      rerender(<ModpackView {...base} name="New" mods={[mod("iris")]} />);
      expect(await screen.findByText("iris")).toBeInTheDocument();
      await act(async () => resolveOld(fetched("sodium")));

      expect(screen.queryByText("sodium")).not.toBeInTheDocument();
    });
  });

  describe("searching mods in the modpack", () => {
    const base = {
      name: "Pack",
      version: "1.20.1",
      modLoader: ModLoader.Fabric,
      isApplied: false,
      lastSynced: 0,
      unknownMods: false,
    };

    const catalog: Record<string, IMod> = {
      sodium: {
        ...fetched("sodium"),
        name: "Sodium",
        slug: "sodium",
        description: "Modern rendering engine for Minecraft",
      },
      iris: {
        ...fetched("iris"),
        name: "Iris Shaders",
        slug: "iris",
        description: "Modern shaders mod compatible with Sodium",
      },
      jei: {
        ...fetched("jei"),
        name: "Just Enough Items",
        slug: "jei",
        description: "View Items and Recipes",
      },
    };

    beforeEach(() => {
      getMod.mockImplementation(
        async (args: { id: string }) => catalog[args.id] ?? fetched(args.id),
      );
    });

    it("filters installed mods by name, description, slug, or id and shows the match count", async () => {
      render(
        <ModpackView
          {...base}
          mods={[
            { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
            { id: "iris", downloadUrl: "", source: ModSource.Modrinth },
            { id: "jei", downloadUrl: "", source: ModSource.CurseForge },
          ]}
        />,
      );
      await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(3));

      const search = screen.getByRole("searchbox", {
        name: /search mods in this modpack/i,
      });
      await userEvent.type(search, "recipes");

      expect(screen.getAllByTestId("mod")).toHaveLength(1);
      expect(screen.getByText("Just Enough Items")).toBeInTheDocument();
      expect(screen.getByText("1 of 3")).toBeInTheDocument();

      // Multi-word query across name and description narrows down further
      await userEvent.clear(search);
      await userEvent.type(search, "sodium shaders");
      expect(screen.getAllByTestId("mod")).toHaveLength(1);
      expect(screen.getByText("Iris Shaders")).toBeInTheDocument();
    });

    it("shows an empty state when nothing matches and lets the user clear the search", async () => {
      render(
        <ModpackView
          {...base}
          mods={[
            { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
            { id: "iris", downloadUrl: "", source: ModSource.Modrinth },
          ]}
        />,
      );
      await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(2));

      const search = screen.getByRole("searchbox");
      await userEvent.type(search, "create");

      expect(screen.queryAllByTestId("mod")).toHaveLength(0);
      expect(screen.getByText('No mods match "create"')).toBeInTheDocument();
      expect(screen.getByText("0 of 2")).toBeInTheDocument();

      await userEvent.click(
        screen.getAllByRole("button", { name: /clear search/i })[1],
      );
      expect(search).toHaveValue("");
      expect(screen.getAllByTestId("mod")).toHaveLength(2);
    });

    it("leaves Ctrl+F alone while a subpage covers the page", async () => {
      render(
        <div className="content-main hidden">
          <ModpackView
            {...base}
            mods={[
              { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
            ]}
          />
        </div>,
      );
      await screen.findByTestId("mod");

      const pressed = new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        cancelable: true,
      });
      window.dispatchEvent(pressed);

      expect(pressed.defaultPrevented).toBe(false);
    });

    it("clears the search on Escape and focuses it on Ctrl+F", async () => {
      render(
        <ModpackView
          {...base}
          mods={[{ id: "sodium", downloadUrl: "", source: ModSource.Modrinth }]}
        />,
      );
      await screen.findByTestId("mod");

      const search = screen.getByRole("searchbox");
      expect(search).not.toHaveFocus();
      await userEvent.keyboard("{Control>}f{/Control}");
      expect(search).toHaveFocus();

      await userEvent.type(search, "iris");
      expect(screen.queryByTestId("mod")).toBeNull();
      await userEvent.keyboard("{Escape}");
      expect(search).toHaveValue("");
      expect(screen.getByTestId("mod")).toBeInTheDocument();
    });

    it("keeps the search when a mod is removed from the same pack and resets when switching packs", async () => {
      const { rerender } = render(
        <ModpackView
          {...base}
          mods={[
            { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
            { id: "iris", downloadUrl: "", source: ModSource.Modrinth },
          ]}
        />,
      );
      await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(2));

      const search = screen.getByRole("searchbox");
      await userEvent.type(search, "sodium");
      expect(screen.getAllByTestId("mod")).toHaveLength(2);

      rerender(
        <ModpackView
          {...base}
          mods={[{ id: "iris", downloadUrl: "", source: ModSource.Modrinth }]}
        />,
      );
      await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(1));
      expect(search).toHaveValue("sodium");

      rerender(
        <ModpackView
          {...base}
          name="OtherPack"
          mods={[{ id: "jei", downloadUrl: "", source: ModSource.CurseForge }]}
        />,
      );
      expect(await screen.findByText("Just Enough Items")).toBeInTheDocument();
      expect(search).toHaveValue("");
    });

    it("filters available updates and identified unknown mods too", async () => {
      getModUpdate.mockImplementation(async (mod: IMod) => ({
        ...mod,
        downloadable: true,
      }));
      identifyUnknownMods.mockResolvedValue([
        {
          file_name: "sodium-0.5.11.jar",
          installed_mod: {
            id: "sodium",
            downloadUrl: "https://cdn.modrinth.com/sodium.jar",
            source: ModSource.Modrinth,
          },
        },
        {
          file_name: "jei-15.jar",
          installed_mod: {
            id: "jei",
            downloadUrl: "https://edge.forgecdn.net/jei.jar",
            source: ModSource.CurseForge,
          },
        },
      ]);

      render(
        <ModpackView
          {...base}
          unknownMods={true}
          mods={[
            { id: "sodium", downloadUrl: "", source: ModSource.Modrinth },
            { id: "jei", downloadUrl: "", source: ModSource.CurseForge },
          ]}
        />,
      );
      await waitFor(() => expect(screen.getAllByTestId("mod")).toHaveLength(2));

      const search = screen.getByRole("searchbox");
      await userEvent.type(search, "jei");

      await userEvent.click(screen.getByRole("button", { name: /update/i }));
      await waitFor(() =>
        expect(screen.getByText("Just Enough Items")).toBeInTheDocument(),
      );
      expect(screen.getAllByTestId("mod")).toHaveLength(1);
      expect(screen.getByText("1 of 2")).toBeInTheDocument();

      await userEvent.click(screen.getByRole("button", { name: /identify/i }));
      await waitFor(() =>
        expect(screen.getByText("jei-15.jar ->")).toBeInTheDocument(),
      );
      expect(screen.queryByText("sodium-0.5.11.jar ->")).toBeNull();
    });

    it("hides the search bar for an empty modpack", () => {
      render(<ModpackView {...base} mods={[]} />);
      expect(screen.queryByRole("searchbox")).toBeNull();
    });
  });

  it("shows an uploaded file from its manifest entry, without a provider", async () => {
    render(
      <ModpackView
        name="Pack"
        version="1.20.1"
        modLoader={ModLoader.Fabric}
        isApplied={false}
        lastSynced={0}
        unknownMods={false}
        mods={[
          {
            id: "a".repeat(128),
            name: "Custom.jar",
            downloadUrl: "https://api.usequadrant.dev/files/Custom.jar",
            source: ModSource.Quadrant,
          },
        ]}
      />,
    );

    expect(await screen.findByText("Custom.jar")).toBeInTheDocument();
    expect(getMod).not.toHaveBeenCalled();
  });

  describe("uploading unknown mods", () => {
    const account = {
      id: "user-1",
      name: "Me",
      login: "me",
      email: "",
      quadrant_sync_limit: 1,
      quadrant_share_limit: 1,
      notifications: [],
    };
    function renderPack(unknownMods = true) {
      return render(
        <ModpackView
          name="Pack"
          version="1.20.1"
          modLoader={ModLoader.Fabric}
          isApplied={false}
          lastSynced={0}
          unknownMods={unknownMods}
          mods={[]}
        />,
      );
    }
    const uploadButton = () =>
      screen.queryByRole("button", { name: /upload/i });

    it("is not offered while signed out", async () => {
      renderPack();
      await waitFor(() => expect(getAccountInfo).toHaveBeenCalled());
      await act(async () => {});
      expect(uploadButton()).not.toBeInTheDocument();
    });

    it("is not offered to an account without the upload privilege", async () => {
      getAccountInfo.mockResolvedValue({ ...account, can_upload_mods: false });
      renderPack();
      await waitFor(() => expect(getAccountInfo).toHaveBeenCalled());
      await act(async () => {});
      expect(uploadButton()).not.toBeInTheDocument();
    });

    it("is not offered, nor the account read, for a pack with no unknown files", async () => {
      getAccountInfo.mockResolvedValue({ ...account, can_upload_mods: true });
      renderPack(false);
      await act(async () => {});
      expect(getAccountInfo).not.toHaveBeenCalled();
      expect(uploadButton()).not.toBeInTheDocument();
    });

    it("opens the upload panel for an account that may upload", async () => {
      getAccountInfo.mockResolvedValue({ ...account, can_upload_mods: true });
      renderPack();

      await userEvent.click(
        await screen.findByRole("button", { name: /upload/i }),
      );

      expect(screen.getByTestId("upload-panel")).toHaveTextContent("Pack");
    });

    it("shows one tool at a time", async () => {
      getAccountInfo.mockResolvedValue({ ...account, can_upload_mods: true });
      getModUpdate.mockImplementation(async (mod: IMod) => ({
        ...mod,
        name: "Newer Sodium",
        downloadable: true,
      }));
      render(
        <ModpackView
          name="Pack"
          version="1.20.1"
          modLoader={ModLoader.Fabric}
          isApplied={false}
          lastSynced={0}
          unknownMods
          mods={[{ id: "sodium", downloadUrl: "", source: ModSource.Modrinth }]}
        />,
      );
      await screen.findByText("sodium");
      const upload = await screen.findByRole("button", { name: /upload/i });
      const update = screen.getByRole("button", { name: /^update$/i });

      await userEvent.click(upload);
      await userEvent.click(update);
      expect(await screen.findByText("Newer Sodium")).toBeInTheDocument();
      expect(screen.queryByTestId("upload-panel")).not.toBeInTheDocument();

      await userEvent.click(upload);
      expect(screen.getByTestId("upload-panel")).toBeInTheDocument();
      await userEvent.click(upload);
      expect(await screen.findByText("sodium")).toBeInTheDocument();
      expect(screen.queryByText("Newer Sodium")).not.toBeInTheDocument();
    });
  });
});
