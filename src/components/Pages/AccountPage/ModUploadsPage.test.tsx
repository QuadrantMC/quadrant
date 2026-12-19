/** @format */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const getModUploads = vi.fn();
const deleteModUpload = vi.fn();
const openIn = vi.fn();
const writeClipboardText = vi.fn();

vi.mock("../../../tools", () => ({
  getModUploads: (...a: unknown[]) => getModUploads(...a),
  deleteModUpload: (...a: unknown[]) => deleteModUpload(...a),
  openIn: (...a: unknown[]) => openIn(...a),
}));

vi.mock("../../../desktop", () => ({
  writeClipboardText: (...a: unknown[]) => writeClipboardText(...a),
}));

import ModUploadsPage from "./ModUploadsPage";

function uploads(files: { id: string; file_name: string }[]) {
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

  it("downloads an upload in the browser", async () => {
    getModUploads.mockResolvedValue(uploads([{ id: "u1", file_name: "Mine.jar" }]));
    render(<ModUploadsPage />);

    await userEvent.click(await screen.findByRole("button", { name: "Download" }));
    expect(openIn).toHaveBeenCalledWith(
      "https://api.usequadrant.dev/files/Mine.jar",
    );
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

  it("keeps the list when it can't be read again after a delete", async () => {
    getModUploads
      .mockResolvedValueOnce(
        uploads([
          { id: "u1", file_name: "Mine.jar" },
          { id: "u2", file_name: "Other.jar" },
        ]),
      )
      .mockRejectedValueOnce(new Error("offline"));
    deleteModUpload.mockResolvedValue(undefined);
    render(<ModUploadsPage />);

    await userEvent.click(
      (await screen.findAllByRole("button", { name: /delete/i }))[0],
    );
    await userEvent.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: /delete/i,
      }),
    );

    expect(await screen.findByRole("alert")).toHaveTextContent(
      /may be out of date.*offline/,
    );
    expect(screen.getByText("Other.jar")).toBeInTheDocument();
  });
});
