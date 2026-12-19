/** @format */

import { useContext, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { MdContentCopy, MdDelete, MdDownload } from "react-icons/md";
import { writeClipboardText } from "../../../desktop";
import { describeError } from "../../../errors";
import { formatDate, formatSize } from "../../../format";
import { ContentContext, ModUpload, ModUploads } from "../../../intefaces";
import {
  deleteModUpload,
  getModUploads,
  modUploadLink,
  openIn,
  tagModUpload,
} from "../../../tools";
import { useReportError } from "../../../useReportError";
import { useReportSuccess } from "../../../useReportSuccess";
import Button from "../../core/Button";
import CancelButton from "../../core/CancelButton";
import CircularProgress from "../../core/CircularProgress";
import ConfirmDialog from "../../core/ConfirmDialog";

/** Who decided against or above the account's own tag, if anyone did. */
function decisionKey(file: ModUpload) {
  if (typeof file.nsfw_override === "boolean") {
    return file.nsfw_override
      ? "uploadedModAdminNsfw"
      : "uploadedModAdminNotNsfw";
  }
  if (
    typeof file.file_nsfw !== "boolean" ||
    file.file_nsfw === (file.nsfw ?? false)
  ) {
    return null;
  }
  return file.file_nsfw
    ? "uploadedModOutvotedNsfw"
    : "uploadedModOutvotedNotNsfw";
}

/** The account's uploaded mods, with its limits and what can be done with each. */
export default function ModUploadsPage() {
  const { t } = useTranslation();
  const context = useContext(ContentContext);
  const reportError = useReportError();
  const reportSuccess = useReportSuccess();
  const [uploads, setUploads] = useState<ModUploads | null>(null);
  const [loadError, setLoadError] = useState<{ error: unknown } | null>(null);
  const [tagging, setTagging] = useState<string[]>([]);
  const [toDelete, setToDelete] = useState<ModUpload | null>(null);

  useEffect(() => {
    let current = true;
    getModUploads().then(
      (next) => {
        if (current) {
          setUploads(next);
          setLoadError(null);
        }
      },
      (error: unknown) => {
        console.error(error);
        if (current) {
          setLoadError({ error });
        }
      },
    );
    return () => {
      current = false;
    };
  }, []);

  const refresh = async () => {
    try {
      setUploads(await getModUploads());
      setLoadError(null);
    } catch (error) {
      console.error(error);
      setLoadError({ error });
    }
  };

  const copyLink = async (file: ModUpload) => {
    try {
      await writeClipboardText(file.download_url);
      reportSuccess(t("uploadedModLinkCopied"));
    } catch (error) {
      reportError(error);
    }
  };

  const tag = async (file: ModUpload, nsfw: boolean) => {
    setTagging((current) => [...current, file.id]);
    try {
      const tagged = await tagModUpload(file.id, nsfw);
      setUploads(
        (current) =>
          current && {
            ...current,
            files: current.files.map((each) =>
              each.id === tagged.id ? tagged : each,
            ),
          },
      );
    } catch (error) {
      reportError(error);
    }
    setTagging((current) => current.filter((id) => id !== file.id));
  };

  const download = async (file: ModUpload) => {
    try {
      await openIn(await modUploadLink(file.id));
    } catch (error) {
      reportError(error);
    }
  };

  return (
    <div className="page-entrance flex w-full min-w-0 flex-col gap-3 px-4 pt-2 pb-5">
      <CancelButton onClick={() => void context.back()} />
      <section
        aria-label={t("uploadedModsTitle")}
        className="w-full min-w-0 bg-slate-800 rounded-4xl p-4 text-left"
      >
        {loadError !== null ? (
          <p role="alert" className="text-center font-normal">
            {describeError(loadError.error, t)}
          </p>
        ) : uploads === null ? (
          <div className="center">
            <CircularProgress />
          </div>
        ) : (
          <>
            <p className="text-center text-sm font-normal text-slate-400">
              {t("uploadUsage", {
                files: uploads.usage.file_count,
                maxFiles: uploads.limits.max_file_count,
                size: formatSize(uploads.usage.total_size),
                maxSize: formatSize(uploads.limits.max_total_size),
                maxFileSize: formatSize(uploads.limits.max_file_size),
              })}
            </p>
            {uploads.files.length === 0 ? (
              <p className="mt-3 text-center font-normal">
                {t("uploadedModsEmpty")}
              </p>
            ) : (
              <ul className="mt-3 flex flex-col gap-2 font-normal">
                {uploads.files.map((file) => {
                  const decision = decisionKey(file);
                  return (
                    <li
                      key={file.id}
                      className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-3xl bg-slate-900 p-3"
                    >
                      <div className="min-w-0 flex-1 basis-60">
                        <p className="font-bold break-words">
                          {file.file_name}
                        </p>
                        <p className="text-xs text-slate-400">
                          {formatSize(file.size)} ·{" "}
                          {formatDate(Date.parse(file.created_at))}
                        </p>
                        <label className="mt-2 flex w-fit cursor-pointer items-center gap-2 text-sm">
                          <input
                            type="checkbox"
                            checked={file.nsfw ?? false}
                            disabled={tagging.includes(file.id)}
                            onChange={(event) =>
                              void tag(file, event.target.checked)
                            }
                            className="size-5 accent-emerald-600"
                          />
                          {t("uploadNsfw")}
                        </label>
                        {decision !== null && (
                          <p className="mt-1 text-xs text-slate-400">
                            {t(decision)}
                          </p>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          onClick={() => copyLink(file)}
                          className="bg-slate-800 hover:bg-slate-600 h-9 px-4 text-sm flex items-center"
                        >
                          {t("uploadedModCopyLink")}
                          <MdContentCopy
                            aria-hidden="true"
                            className="ml-2 h-5 w-5"
                          />
                        </Button>
                        <Button
                          onClick={() => download(file)}
                          className="bg-slate-800 hover:bg-slate-600 h-9 px-4 text-sm flex items-center"
                        >
                          {t("uploadedModDownload")}
                          <MdDownload
                            aria-hidden="true"
                            className="ml-2 h-5 w-5"
                          />
                        </Button>
                        <Button
                          onClick={() => setToDelete(file)}
                          className="bg-slate-800 hover:bg-red-700 h-9 px-4 text-sm flex items-center"
                        >
                          {t("delete")}
                          <MdDelete
                            aria-hidden="true"
                            className="ml-2 h-5 w-5"
                          />
                        </Button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </>
        )}
      </section>
      <ConfirmDialog
        open={toDelete !== null}
        title={t("uploadedModDeleteTitle", { name: toDelete?.file_name ?? "" })}
        message={t("uploadedModDeleteText")}
        confirmLabel={t("delete")}
        onCancel={() => setToDelete(null)}
        onConfirm={async () => {
          if (toDelete === null) {
            return;
          }
          try {
            await deleteModUpload(toDelete.id);
          } catch (error) {
            reportError(error);
          }
          await refresh();
        }}
      />
    </div>
  );
}
