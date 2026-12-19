/** @format */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const getModUploads = vi.fn();
const deleteModUpload = vi.fn();
const modUploadLink = vi.fn();
const openIn = vi.fn();
const writeClipboardText = vi.fn();

vi.mock("../../../tools", () => ({
  getModUploads: (...a: unknown[]) => getModUploads(...a),
  deleteModUpload: (...a: unknown[]) => deleteModUpload(...a),
  modUploadLink: (...a: unknown[]) => modUploadLink(...a),
  openIn: (...a: unknown[]) => openIn(...a),
}));

vi.mock("../../../desktop", () => ({
  writeClipboardText: (...a: unknown[]) => writeClipboardText(...a),
}));

import ModUploadsPage from "./ModUploadsPage";

function uploads(files: { id: string; file_name: string; nsfw?: boolean }[]) {
  return {
    can_upload: true,
    limits: {
      max_file_size: 52428800,
      max_file_count: 25,
      max_total_size: 524288000,
    },
    usage: { file_count: files.length, total_size: 2048 * files.length },
    files: files.map((file) => ({
      ...file,
      sha512: "a".repeat(128),
      size: 2048,
      created_at: "2026-12-18T10:00:00Z",
      download_url: `https://api.usequadrant.dev/files/${file.file_name}`,
    })),
  };
}

beforeEach(() => {
  vi.clearAllMocks();
});

describe("ModUploadsPage", () => {
  it("lists the uploads with the account's usage against its limits", async () => {
    getModUploads.mockResolvedValue(uploads([{ id: "u1", file_name: "Mine.jar" }]));
    render(<ModUploadsPage />);

    expect(await screen.findByText("Mine.jar")).toBeInTheDocument();
    expect(screen.getByText(/1 of 25 files/)).toBeInTheDocument();
  });

  it("copies an upload's download link", async () => {
    getModUploads.mockResolvedValue(uploads([{ id: "u1", file_name: "Mine.jar" }]));
    render(<ModUploadsPage />);

    await userEvent.click(await screen.findByRole("button", { name: "Copy link" }));
    expect(writeClipboardText).toHaveBeenCalledWith(
      "https://api.usequadrant.dev/files/Mine.jar",
    );
  });

  it("names an upload tagged as adult content", async () => {
    getModUploads.mockResolvedValue(
      uploads([
        { id: "u1", file_name: "Mine.jar", nsfw: true },
        { id: "u2", file_name: "Plain.jar", nsfw: false },
      ]),
    );
    render(<ModUploadsPage />);

    expect(await screen.findAllByText(/Adult content/)).toHaveLength(1);
  });

  it("downloads an upload in the browser through a link that needs no session", async () => {
    modUploadLink.mockResolvedValue("https://bucket.example/signed");
    getModUploads.mockResolvedValue(uploads([{ id: "u1", file_name: "Mine.jar" }]));
    render(<ModUploadsPage />);

    await userEvent.click(await screen.findByRole("button", { name: "Download" }));
    expect(modUploadLink).toHaveBeenCalledWith("u1");
    expect(openIn).toHaveBeenCalledWith("https://bucket.example/signed");
  });

  it("deletes an upload only after the user confirms, then refreshes", async () => {
    getModUploads
      .mockResolvedValueOnce(uploads([{ id: "u1", file_name: "Mine.jar" }]))
      .mockResolvedValueOnce(uploads([]));
    deleteModUpload.mockResolvedValue(undefined);
    render(<ModUploadsPage />);

    await userEvent.click(await screen.findByRole("button", { name: /delete/i }));
    expect(deleteModUpload).not.toHaveBeenCalled();
    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByText(/won't be able to download it anymore/),
    ).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: /delete/i }));

    await waitFor(() => expect(deleteModUpload).toHaveBeenCalledWith("u1"));
    expect(await screen.findByText(/haven't uploaded any mods/)).toBeInTheDocument();
  });
});
