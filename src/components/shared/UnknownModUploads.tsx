/** @format */

import { useEffect, useState } from "react";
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

type FileStatus =
  | { kind: "working" }
  | { kind: "failed"; message: string };

type Confirmation =
  | { kind: "uploadPublished"; file: UnknownModFile }
  | { kind: "useExisting"; file: UnknownModFile; reason: LimitReason };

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

function describeOutcomeFailure(outcome: UploadOutcome, t: TFunction) {
  switch (outcome.kind) {
    case "refused":
      return t("uploadRefused", { reason: t(LIMIT_KEYS[outcome.reason]) });
    case "alreadyInPack":
      return describeBlocker(outcome, t);
    default:
      return null;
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
  const [unknown, setUnknown] = useState<UnknownModFiles | null>(null);
  const [uploads, setUploads] = useState<ModUploads | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [statuses, setStatuses] = useState<Record<string, FileStatus>>({});
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [batch, setBatch] = useState<{ current: number; total: number } | null>(
    null,
  );

  const refresh = async () => {
    try {
      const [files, account] = await Promise.all([
        listUnknownMods(modpack),
        getModUploads(),
      ]);
      setUnknown(files);
      setUploads(account);
      setLoadError(null);
    } catch (error) {
      console.error(error);
      setLoadError(describeError(error, t));
    }
  };

  useEffect(() => {
    setUnknown(null);
    setStatuses({});
    refresh().catch(console.error);
  }, [modpack]);

  const setStatus = (fileName: string, status: FileStatus | null) =>
    setStatuses((current) => {
      const next = { ...current };
      if (status === null) {
        delete next[fileName];
      } else {
        next[fileName] = status;
      }
      return next;
    });

  /** Runs one action on a file; answers whether it ended in the pack. */
  const run = async (
    file: UnknownModFile,
    action: () => Promise<UploadOutcome | null>,
  ): Promise<boolean> => {
    setStatus(file.file_name, { kind: "working" });
    try {
      const outcome = await action();
      if (outcome?.kind === "existingCopyAvailable") {
        setStatus(file.file_name, null);
        setConfirmation({ kind: "useExisting", file, reason: outcome.reason });
        return false;
      }
      const failure = outcome && describeOutcomeFailure(outcome, t);
      if (failure) {
        setStatus(file.file_name, { kind: "failed", message: failure });
        return false;
      }
      setStatus(file.file_name, null);
      return true;
    } catch (error) {
      console.error(error);
      setStatus(file.file_name, {
        kind: "failed",
        message: describeError(error, t),
      });
      return false;
    }
  };

  const added = async (file: UnknownModFile) => {
    reportSuccess(t("uploadAdded", { name: file.file_name }));
    await refresh();
  };

  const upload = async (file: UnknownModFile, referenceExisting = false) => {
    if (
      await run(file, () =>
        uploadUnknownMod(modpack, file.file_name, referenceExisting),
      )
    ) {
      await added(file);
    }
  };

  const addFromProvider = async (file: UnknownModFile, match: LocalMod) => {
    if (
      await run(file, async () => {
        await registerMod(match, modpack);
        return null;
      })
    ) {
      await added(file);
    }
  };

  const tooLarge = (file: UnknownModFile) =>
    uploads !== null && file.size > uploads.limits.max_file_size;
  const plainUploads = (unknown?.files ?? []).filter(
    (file) => !file.blocker && file.matches.length === 0 && !tooLarge(file),
  );

  const uploadAll = async () => {
    const queue = plainUploads;
    let succeeded = 0;
    for (const [index, file] of queue.entries()) {
      setBatch({ current: index + 1, total: queue.length });
      if (
        await run(file, () => uploadUnknownMod(modpack, file.file_name, false))
      ) {
        succeeded++;
      }
    }
    setBatch(null);
    if (succeeded > 0) {
      reportSuccess(t("uploadAllDone", { amount: succeeded }));
    }
    await refresh();
  };

  if (loadError !== null && unknown === null) {
    return (
      <div role="alert" className="bg-slate-800 rounded-4xl p-4 my-2">
        {loadError}
      </div>
    );
  }
  if (unknown === null || uploads === null) {
    return (
      <div className="bg-slate-800 w-full center h-min p-4 rounded-4xl">
        <CircularProgress />
      </div>
    );
  }

  const busy = batch !== null;

  return (
    <div className="bg-slate-800 rounded-4xl p-4 my-2 flex flex-col gap-3">
      <p className="flex items-start gap-2 rounded-3xl bg-slate-700 p-3 text-sm">
        <MdInfoOutline aria-hidden="true" className="h-5 w-5 shrink-0" />
        {t("uploadPublicNotice")}
      </p>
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
          const status = statuses[file.file_name];
          const working = busy || status?.kind === "working";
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
                {status?.kind === "working" && (
                  <span
                    role="status"
                    aria-label={t("uploadWorking")}
                    className="size-6 shrink-0 animate-spin rounded-full border-2 border-slate-600 border-t-emerald-400 motion-reduce:animate-none"
                  />
                )}
                {file.blocker === null &&
                  (file.matches.length > 0 ? (
                    <>
                      {file.matches.map((match) => (
                        <Button
                          key={match.source + match.id}
                          disabled={working}
                          onClick={() => addFromProvider(file, match)}
                          className={primaryButton}
                        >
                          {t("uploadAddFrom", {
                            provider: providerName(match.source),
                          })}
                        </Button>
                      ))}
                      <Button
                        disabled={working}
                        onClick={() =>
                          setConfirmation({ kind: "uploadPublished", file })
                        }
                        className={secondaryButton}
                      >
                        {t("uploadAnyway")}
                      </Button>
                    </>
                  ) : tooLarge(file) ? (
                    <Button
                      disabled={working}
                      onClick={() => upload(file)}
                      className={secondaryButton}
                    >
                      {t("uploadUseExisting")}
                    </Button>
                  ) : (
                    <Button
                      disabled={working}
                      onClick={() => upload(file)}
                      className={primaryButton}
                    >
                      {t("uploadFile")}
                      <MdCloudUpload aria-hidden="true" className="ml-2 h-5 w-5" />
                    </Button>
                  ))}
              </div>
              {file.blocker !== null && (
                <p className="text-sm text-slate-400">
                  {describeBlocker(file.blocker, t)}
                </p>
              )}
              {file.blocker === null && file.matches.length > 0 && (
                <p className="flex items-center gap-2 text-sm text-amber-300">
                  <MdWarning aria-hidden="true" className="h-5 w-5 shrink-0" />
                  {t("uploadPublishedOn", {
                    providers: providerNames(file.matches),
                  })}
                </p>
              )}
              {file.blocker === null &&
                file.matches.length === 0 &&
                tooLarge(file) && (
                  <p className="text-sm text-slate-400">
                    {t("uploadOverLimitTooLarge")}
                  </p>
                )}
              {status?.kind === "failed" && (
                <p role="alert" className="text-sm text-red-300">
                  {status.message}
                </p>
              )}
            </li>
          );
        })}
      </ul>
      <ConfirmDialog
        open={confirmation?.kind === "uploadPublished"}
        title={t("uploadAnywayTitle", {
          name: confirmation?.file.file_name ?? "",
        })}
        message={t("uploadAnywayText", {
          providers: confirmation
            ? providerNames(confirmation.file.matches)
            : "",
        })}
        confirmLabel={t("uploadAnyway")}
        onCancel={() => setConfirmation(null)}
        onConfirm={async () => {
          if (confirmation) {
            await upload(confirmation.file);
          }
        }}
      />
      <ConfirmDialog
        open={confirmation?.kind === "useExisting"}
        title={t("uploadUseExistingTitle", {
          name: confirmation?.file.file_name ?? "",
        })}
        message={t("uploadUseExistingText", {
          reason:
            confirmation?.kind === "useExisting"
              ? t(LIMIT_KEYS[confirmation.reason])
              : "",
        })}
        confirmLabel={t("uploadUseExistingConfirm")}
        onCancel={() => setConfirmation(null)}
        onConfirm={async () => {
          if (confirmation) {
            await upload(confirmation.file, true);
          }
        }}
      />
    </div>
  );
}
