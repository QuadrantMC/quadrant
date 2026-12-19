/** @format */

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { MdCloudUpload, MdInfoOutline, MdWarning } from "react-icons/md";
import { describeError } from "../../errors";
import { formatSize } from "../../format";
import {
  LimitReason,
  LocalMod,
  ModSource,
  ModUploads,
  UnknownModFile,
  UnknownModFiles,
  UploadBlocker,
  UploadOutcome,
} from "../../intefaces";
import {
  getModUploads,
  listUnknownMods,
  registerMod,
  uploadUnknownMod,
} from "../../tools";
import { useReportSuccess } from "../../useReportSuccess";
import Button from "../core/Button";
import CircularProgress from "../core/CircularProgress";
import ConfirmDialog from "../core/ConfirmDialog";

/** Why a file the user acted on did not end up in the pack. */
type NotAdded =
  | { kind: "refused"; reason: LimitReason }
  | { kind: "declinedExisting" }
  | { kind: "alreadyInPack"; name: string };

/** Where a file is in this session; a file with no entry is idle. */
type FileState =
  | { kind: "idle" }
  | { kind: "working" }
  | { kind: "added"; from: ModSource }
  | { kind: "needsAgreement"; reason: LimitReason }
  | { kind: "blocked"; why: NotAdded }
  | { kind: "failed"; message: string };

const IDLE: FileState = { kind: "idle" };

const LIMIT_KEYS: Record<LimitReason, string> = {
  tooLarge: "uploadOverLimitTooLarge",
  fileCount: "uploadOverLimitFileCount",
  storage: "uploadOverLimitStorage",
};

function providerName(source: ModSource): string {
  return source === ModSource.CurseForge ? "CurseForge" : "Modrinth";
}

function providerNames(matches: LocalMod[]): string {
  return [...new Set(matches.map((match) => providerName(match.source)))].join(
    ", ",
  );
}

function stateAfter(outcome: UploadOutcome): FileState {
  switch (outcome.kind) {
    case "uploaded":
    case "alreadyOwned":
    case "referencedExisting":
      return { kind: "added", from: ModSource.Quadrant };
    case "existingCopyAvailable":
      return { kind: "needsAgreement", reason: outcome.reason };
    case "refused":
      return { kind: "blocked", why: outcome };
    case "alreadyInPack":
      return { kind: "blocked", why: outcome };
  }
}

function describeBlocker(blocker: UploadBlocker, t: TFunction) {
  switch (blocker.kind) {
    case "badName":
      return t("uploadBlockedBadName");
    case "notAJar":
      return t("uploadBlockedNotAJar");
    case "alreadyInPack":
      return t("uploadBlockedAlreadyInPack", { name: blocker.name });
  }
}

function describeNotAdded(why: NotAdded, t: TFunction) {
  switch (why.kind) {
    case "refused":
      return t("uploadRefused", { reason: t(LIMIT_KEYS[why.reason]) });
    case "declinedExisting":
      return t("uploadDeclinedExisting");
    case "alreadyInPack":
      return describeBlocker(why, t);
  }
}

async function loadPanel(modpack: string) {
  const [unknown, uploads] = await Promise.all([
    listUnknownMods(modpack),
    getModUploads(),
  ]);
  return { unknown, uploads };
}

const secondaryButton =
  "bg-slate-700 hover:bg-slate-600 h-9 px-4 text-sm flex items-center";
const primaryButton =
  "bg-blue-600 hover:bg-blue-700 h-9 px-4 text-sm flex items-center";

/**
 * Uploads a pack's unknown jars to Quadrant, so sharing or syncing the pack
 * carries them. Only shown to accounts that may upload.
 */
export default function UnknownModUploads({ modpack }: { modpack: string }) {
  const { t } = useTranslation();
  const reportSuccess = useReportSuccess();
  const [loaded, setLoaded] = useState<{
    unknown: UnknownModFiles;
    uploads: ModUploads;
  } | null>(null);
  const [loadError, setLoadError] = useState<{ error: unknown } | null>(null);
  const [states, setStates] = useState<Record<string, FileState>>({});
  // The tags changed in this session, by file name.
  const [tags, setTags] = useState<Record<string, boolean>>({});
  const [confirmPublished, setConfirmPublished] =
    useState<UnknownModFile | null>(null);
  const [batch, setBatch] = useState<{ current: number; total: number } | null>(
    null,
  );
  // Work still running when the panel closes stops after its current file
  // and leaves the state of the closed panel alone.
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    let ignore = false;
    loadPanel(modpack).then(
      (next) => {
        if (!ignore) {
          setLoaded(next);
          setLoadError(null);
        }
      },
      (error: unknown) => {
        console.error(error);
        if (!ignore) {
          setLoadError({ error });
        }
      },
    );
    return () => {
      ignore = true;
    };
  }, [modpack]);

  const ifMounted = (update: () => void) => {
    if (mounted.current) {
      update();
    }
  };

  const refresh = async () => {
    try {
      const next = await loadPanel(modpack);
      ifMounted(() => {
        setLoaded(next);
        setLoadError(null);
      });
    } catch (error) {
      console.error(error);
      ifMounted(() => setLoadError({ error }));
    }
  };

  const setState = (fileName: string, state: FileState) =>
    ifMounted(() =>
      setStates((current) => ({ ...current, [fileName]: state })),
    );
  const stateOf = (file: UnknownModFile) => states[file.file_name] ?? IDLE;

  /** A file uploaded before keeps its tag until the user changes it here. */
  const isNsfw = (file: UnknownModFile) =>
    tags[file.file_name] ??
    loaded?.uploads.files.find((upload) => upload.sha512 === file.sha512)
      ?.nsfw ??
    false;

  /** Runs one action on a file and answers the state it left the file in. */
  const run = async (
    file: UnknownModFile,
    action: () => Promise<FileState>,
  ): Promise<FileState> => {
    setState(file.file_name, { kind: "working" });
    let next: FileState;
    try {
      next = await action();
    } catch (error) {
      console.error(error);
      next = { kind: "failed", message: describeError(error, t) };
    }
    setState(file.file_name, next);
    return next;
  };

  const upload = async (file: UnknownModFile, referenceExisting = false) => {
    const next = await run(file, async () =>
      stateAfter(
        await uploadUnknownMod(
          modpack,
          file.file_name,
          isNsfw(file),
          referenceExisting,
        ),
      ),
    );
    if (next.kind === "added") {
      ifMounted(() =>
        reportSuccess(t("uploadAdded", { name: file.file_name })),
      );
      await refresh();
    }
  };

  const addFromProvider = async (file: UnknownModFile, match: LocalMod) => {
    const next = await run(file, async () => {
      await registerMod(match, modpack);
      return { kind: "added", from: match.source };
    });
    if (next.kind === "added") {
      ifMounted(() =>
        reportSuccess(t("uploadAdded", { name: file.file_name })),
      );
      await refresh();
    }
  };

  const declineExisting = (file: UnknownModFile) =>
    ifMounted(() =>
      setStates((current) =>
        current[file.file_name]?.kind === "needsAgreement"
          ? {
              ...current,
              [file.file_name]: {
                kind: "blocked",
                why: { kind: "declinedExisting" },
              },
            }
          : current,
      ),
    );

  const files = loaded?.unknown.files ?? [];
  const tooLarge = (file: UnknownModFile) =>
    loaded !== null && file.size > loaded.uploads.limits.max_file_size;
  const untried = (file: UnknownModFile) => {
    const kind = stateOf(file).kind;
    return file.blocker === null && (kind === "idle" || kind === "failed");
  };
  // A file the user declined or a limit refused can still be tried again by
  // hand, but Upload all leaves it alone.
  const actionable = (file: UnknownModFile) => {
    const state = stateOf(file);
    return (
      untried(file) ||
      (file.blocker === null &&
        state.kind === "blocked" &&
        state.why.kind !== "alreadyInPack")
    );
  };
  const plainUploads = files.filter(
    (file) => untried(file) && file.matches.length === 0 && !tooLarge(file),
  );
  const busy =
    batch !== null ||
    Object.values(states).some((state) => state.kind === "working");
  const awaitingAgreement = files.filter(
    (file) => stateOf(file).kind === "needsAgreement",
  );
  // Asked one at a time once nothing runs, so a batch can't lose any.
  const asking = busy ? undefined : awaitingAgreement[0];
  const askingState = asking && stateOf(asking);

  const uploadAll = async () => {
    const queue = plainUploads;
    let succeeded = 0;
    for (const [index, file] of queue.entries()) {
      if (!mounted.current) {
        return;
      }
      setBatch({ current: index + 1, total: queue.length });
      const next = await run(file, async () =>
        stateAfter(
          await uploadUnknownMod(modpack, file.file_name, isNsfw(file)),
        ),
      );
      if (next.kind === "added") {
        succeeded++;
      }
    }
    if (!mounted.current) {
      return;
    }
    setBatch(null);
    if (succeeded > 0) {
      reportSuccess(t("uploadAllDone", { amount: succeeded }));
    }
    await refresh();
  };

  if (loaded === null) {
    return loadError !== null ? (
      <div role="alert" className="bg-slate-800 rounded-4xl p-4 my-2">
        {describeError(loadError.error, t)}
      </div>
    ) : (
      <div className="bg-slate-800 w-full center h-min p-4 rounded-4xl">
        <CircularProgress />
      </div>
    );
  }
  const { unknown, uploads } = loaded;

  return (
    <div className="bg-slate-800 rounded-4xl p-4 my-2 flex flex-col gap-3">
      <p className="flex items-start gap-2 rounded-3xl bg-slate-700 p-3 text-sm">
        <MdInfoOutline aria-hidden="true" className="h-5 w-5 shrink-0" />
        {t("uploadPublicNotice")} {t("uploadNsfwNotice")}
      </p>
      {loadError !== null && (
        <p role="alert" className="text-sm text-red-300">
          {t("uploadRefreshFailed", {
            error: describeError(loadError.error, t),
          })}
        </p>
      )}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-sm text-slate-400">
          {t("uploadUsage", {
            files: uploads.usage.file_count,
            maxFiles: uploads.limits.max_file_count,
            size: formatSize(uploads.usage.total_size),
            maxSize: formatSize(uploads.limits.max_total_size),
            maxFileSize: formatSize(uploads.limits.max_file_size),
          })}
        </p>
        <Button
          disabled={busy || plainUploads.length === 0}
          onClick={uploadAll}
          className="bg-emerald-600 hover:bg-emerald-700 h-9 px-4 flex items-center"
        >
          {batch
            ? t("uploadAllProgress", batch)
            : t("uploadAll", { amount: plainUploads.length })}
          <MdCloudUpload aria-hidden="true" className="ml-2 h-5 w-5" />
        </Button>
      </div>
      {unknown.provider_check_failed && (
        <p className="flex items-center gap-2 text-sm text-amber-300">
          <MdWarning aria-hidden="true" className="h-5 w-5 shrink-0" />
          {t("uploadProviderCheckFailed")}
        </p>
      )}
      {unknown.files.length === 0 && (
        <p className="text-center">{t("uploadNoUnknownMods")}</p>
      )}
      <ul className="flex flex-col gap-2">
        {unknown.files.map((file) => {
          const state = stateOf(file);
          const offered = actionable(file);
          return (
            <li
              key={file.file_name}
              aria-label={file.file_name}
              className="rounded-3xl bg-slate-900 p-3 flex flex-col gap-2"
            >
              <div className="flex flex-wrap items-center gap-3">
                <div className="min-w-0 flex-1">
                  <p className="font-bold break-words">{file.file_name}</p>
                  <p className="text-xs text-slate-400">
                    {formatSize(file.size)}
                  </p>
                </div>
                {state.kind === "working" && (
                  <span
                    role="status"
                    aria-label={t("uploadWorking")}
                    className="size-6 shrink-0 animate-spin rounded-full border-2 border-slate-600 border-t-emerald-400 motion-reduce:animate-none"
                  />
                )}
                {offered &&
                  (file.matches.length > 0 ? (
                    <>
                      {file.matches.map((match) => (
                        <Button
                          key={match.source + match.id}
                          disabled={busy}
                          onClick={() => addFromProvider(file, match)}
                          className={primaryButton}
                        >
                          {t("uploadAddFrom", {
                            provider: providerName(match.source),
                          })}
                        </Button>
                      ))}
                      <Button
                        disabled={busy}
                        onClick={() => setConfirmPublished(file)}
                        className={secondaryButton}
                      >
                        {t("uploadAnyway")}
                      </Button>
                    </>
                  ) : tooLarge(file) ? (
                    <Button
                      disabled={busy}
                      onClick={() => upload(file)}
                      className={secondaryButton}
                    >
                      {t("uploadUseExisting")}
                    </Button>
                  ) : (
                    <Button
                      disabled={busy}
                      onClick={() => upload(file)}
                      className={primaryButton}
                    >
                      {t("uploadFile")}
                      <MdCloudUpload
                        aria-hidden="true"
                        className="ml-2 h-5 w-5"
                      />
                    </Button>
                  ))}
              </div>
              {offered && !tooLarge(file) && (
                <label className="flex w-fit cursor-pointer items-center gap-2 text-sm font-normal">
                  <input
                    type="checkbox"
                    checked={isNsfw(file)}
                    disabled={busy}
                    onChange={(event) => {
                      const nsfw = event.target.checked;
                      setTags((current) => ({
                        ...current,
                        [file.file_name]: nsfw,
                      }));
                    }}
                    className="size-5 accent-emerald-600"
                  />
                  {t("uploadNsfw")}
                </label>
              )}
              {state.kind === "added" ? (
                <p className="text-sm text-emerald-300">
                  {state.from === ModSource.Quadrant
                    ? t("uploadAdded", { name: file.file_name })
                    : t("uploadAddedFrom", {
                        provider: providerName(state.from),
                      })}
                </p>
              ) : file.blocker !== null ? (
                <p className="text-sm text-slate-400">
                  {describeBlocker(file.blocker, t)}
                </p>
              ) : (
                <>
                  {file.matches.length > 0 && (
                    <p className="flex items-center gap-2 text-sm text-amber-300">
                      <MdWarning
                        aria-hidden="true"
                        className="h-5 w-5 shrink-0"
                      />
                      {t("uploadPublishedOn", {
                        providers: providerNames(file.matches),
                      })}
                    </p>
                  )}
                  {file.matches.length === 0 && tooLarge(file) && (
                    <p className="text-sm text-slate-400">
                      {t("uploadOverLimitTooLarge")}
                    </p>
                  )}
                </>
              )}
              {state.kind === "needsAgreement" && (
                <p className="text-sm text-amber-300">
                  {t("uploadAwaitingAgreement")}
                </p>
              )}
              {/* A refreshed listing can name the same reason as its blocker. */}
              {state.kind === "blocked" && file.blocker === null && (
                <p role="alert" className="text-sm text-red-300">
                  {describeNotAdded(state.why, t)}
                </p>
              )}
              {state.kind === "failed" && (
                <p role="alert" className="text-sm text-red-300">
                  {state.message}
                </p>
              )}
            </li>
          );
        })}
      </ul>
      <ConfirmDialog
        open={confirmPublished !== null}
        title={t("uploadAnywayTitle", {
          name: confirmPublished?.file_name ?? "",
        })}
        message={t("uploadAnywayText", {
          providers: confirmPublished
            ? providerNames(confirmPublished.matches)
            : "",
        })}
        confirmLabel={t("uploadAnyway")}
        onCancel={() => setConfirmPublished(null)}
        onConfirm={async () => {
          if (confirmPublished) {
            await upload(confirmPublished);
          }
        }}
      />
      <ConfirmDialog
        open={asking !== undefined}
        title={t("uploadUseExistingTitle", { name: asking?.file_name ?? "" })}
        message={t("uploadUseExistingText", {
          reason:
            askingState?.kind === "needsAgreement"
              ? t(LIMIT_KEYS[askingState.reason])
              : "",
        })}
        confirmLabel={t("uploadUseExistingConfirm")}
        onCancel={() => asking && declineExisting(asking)}
        onConfirm={async () => {
          if (asking) {
            await upload(asking, true);
          }
        }}
      />
    </div>
  );
}
