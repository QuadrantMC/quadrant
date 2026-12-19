/** @format */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ModSource, UnknownModFile } from "../../intefaces";

const listUnknownMods = vi.fn();
const getModUploads = vi.fn();
const uploadUnknownMod = vi.fn();
const registerMod = vi.fn();

vi.mock("../../tools", () => ({
  listUnknownMods: (...a: unknown[]) => listUnknownMods(...a),
  getModUploads: (...a: unknown[]) => getModUploads(...a),
  uploadUnknownMod: (...a: unknown[]) => uploadUnknownMod(...a),
  registerMod: (...a: unknown[]) => registerMod(...a),
}));

import UnknownModUploads from "./UnknownModUploads";

const MiB = 1024 * 1024;

function jar(fileName: string, over: Partial<UnknownModFile> = {}): UnknownModFile {
  return {
    file_name: fileName,
    size: MiB,
    sha512: "a".repeat(128),
    blocker: null,
    matches: [],
    ...over,
  };
}

function account(maxFileSize = 50 * MiB) {
  return {
    can_upload: true,
    limits: {
      max_file_size: maxFileSize,
      max_file_count: 25,
      max_total_size: 500 * MiB,
    },
    usage: { file_count: 0, total_size: 0 },
    files: [],
  };
}

function listing(...files: UnknownModFile[]) {
  return { files, provider_check_failed: false };
}

const row = (name: string) => screen.findByRole("listitem", { name });

beforeEach(() => {
  vi.clearAllMocks();
  getModUploads.mockResolvedValue(account());
});

describe("UnknownModUploads", () => {
  it("says uploads are public before anything is uploaded", async () => {
    listUnknownMods.mockResolvedValue(listing(jar("Custom.jar")));
    render(<UnknownModUploads modpack="Pack" />);

    expect(
      await screen.findByText(/Anyone who has the link can download/),
    ).toBeInTheDocument();
    expect(screen.getByText(/0 of 25 files/)).toBeInTheDocument();
  });

  it("uploads a file and refreshes the pack's unknown files", async () => {
    listUnknownMods
      .mockResolvedValueOnce(listing(jar("Custom.jar")))
      .mockResolvedValueOnce(listing());
    uploadUnknownMod.mockResolvedValue({
      kind: "uploaded",
      upload: { id: "u1" },
    });
    render(<UnknownModUploads modpack="Pack" />);

    await userEvent.click(
      within(await row("Custom.jar")).getByRole("button", { name: /^upload$/i }),
    );

    expect(uploadUnknownMod).toHaveBeenCalledWith("Pack", "Custom.jar", false);
    expect(
      await screen.findByText(/Every file in this modpack is accounted for/),
    ).toBeInTheDocument();
    expect(listUnknownMods).toHaveBeenCalledTimes(2);
    expect(getModUploads).toHaveBeenCalledTimes(2);
  });

  it("offers no upload for a file over the size limit, only someone else's copy", async () => {
    getModUploads.mockResolvedValue(account(MiB / 2));
    listUnknownMods.mockResolvedValue(listing(jar("Big.jar")));
    uploadUnknownMod
      .mockResolvedValueOnce({ kind: "existingCopyAvailable", reason: "tooLarge" })
      .mockResolvedValueOnce({ kind: "referencedExisting", download_url: "x" });
    render(<UnknownModUploads modpack="Pack" />);

    const big = await row("Big.jar");
    expect(
      within(big).queryByRole("button", { name: /^upload$/i }),
    ).not.toBeInTheDocument();
    expect(within(big).getByText(/larger than your upload limit/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /upload all/i }),
    ).toBeDisabled();

    await userEvent.click(
      within(big).getByRole("button", { name: /existing copy/i }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(/can be deleted at any time/)).toBeInTheDocument();
    await userEvent.click(
      within(dialog).getByRole("button", { name: /use their copy/i }),
    );

    await waitFor(() =>
      expect(uploadUnknownMod).toHaveBeenLastCalledWith("Pack", "Big.jar", true),
    );
  });

  it("refuses a file over a limit that nobody else uploaded, naming the limit", async () => {
    listUnknownMods.mockResolvedValue(listing(jar("Custom.jar")));
    uploadUnknownMod.mockResolvedValue({ kind: "refused", reason: "fileCount" });
    render(<UnknownModUploads modpack="Pack" />);

    await userEvent.click(
      within(await row("Custom.jar")).getByRole("button", { name: /^upload$/i }),
    );

    expect(await screen.findByRole("alert")).toHaveTextContent(
      /file limit.*Nobody else has uploaded this file/,
    );
  });

  it("urges adding a published file from its provider, and asks before uploading it", async () => {
    const match = {
      id: "AANobbMI",
      source: ModSource.Modrinth,
      downloadUrl: "https://cdn.modrinth.com/data/sodium.jar",
    };
    listUnknownMods.mockResolvedValue(
      listing(jar("sodium.jar", { matches: [match] })),
    );
    uploadUnknownMod.mockResolvedValue({ kind: "uploaded", upload: {} });
    render(<UnknownModUploads modpack="Pack" />);

    const sodium = await row("sodium.jar");
    expect(within(sodium).getByText(/published on Modrinth/)).toBeInTheDocument();
    const addFrom = within(sodium).getByRole("button", { name: /add from modrinth/i });
    expect(addFrom.className).toContain("bg-blue-600");
    const anyway = within(sodium).getByRole("button", { name: /upload anyway/i });
    expect(anyway.className).not.toContain("bg-blue-600");

    await userEvent.click(anyway);
    expect(uploadUnknownMod).not.toHaveBeenCalled();
    await userEvent.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: /upload anyway/i,
      }),
    );
    await waitFor(() =>
      expect(uploadUnknownMod).toHaveBeenCalledWith("Pack", "sodium.jar", false),
    );

    await userEvent.click(addFrom);
    await waitFor(() => expect(registerMod).toHaveBeenCalledWith(match, "Pack"));
  });

  it("explains why a file can't be uploaded at all", async () => {
    listUnknownMods.mockResolvedValue(
      listing(
        jar("readme.jar", { blocker: { kind: "notAJar" } }),
        jar("Copy.jar", { blocker: { kind: "alreadyInPack", name: "Sodium" } }),
      ),
    );
    render(<UnknownModUploads modpack="Pack" />);

    const readme = await row("readme.jar");
    expect(within(readme).getByText(/isn't a jar file/)).toBeInTheDocument();
    expect(within(readme).queryByRole("button")).not.toBeInTheDocument();
    const copy = await row("Copy.jar");
    expect(
      within(copy).getByText("This file is already in the modpack as Sodium."),
    ).toBeInTheDocument();
    expect(within(copy).queryByRole("button")).not.toBeInTheDocument();
  });

  it("says a file is already in the pack instead of uploading it", async () => {
    listUnknownMods.mockResolvedValue(listing(jar("Copy.jar")));
    uploadUnknownMod.mockResolvedValue({ kind: "alreadyInPack", name: "Mine.jar" });
    render(<UnknownModUploads modpack="Pack" />);

    await userEvent.click(
      within(await row("Copy.jar")).getByRole("button", { name: /^upload$/i }),
    );

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "This file is already in the modpack as Mine.jar.",
    );
  });

  it("still allows uploads when the providers couldn't be asked", async () => {
    listUnknownMods.mockResolvedValue({
      files: [jar("Custom.jar")],
      provider_check_failed: true,
    });
    render(<UnknownModUploads modpack="Pack" />);

    expect(
      await screen.findByText(/couldn't check whether these files are on Modrinth/),
    ).toBeInTheDocument();
    expect(
      within(await row("Custom.jar")).getByRole("button", { name: /^upload$/i }),
    ).toBeEnabled();
  });
});
