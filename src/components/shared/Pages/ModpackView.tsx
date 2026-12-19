/** @format */

import quadrantLocale from "../../../i18n";
import {
  ContentContext,
  FetchedIdentifiedMod,
  IMod,
  LocalModpack,
  ModpackViewContext,
  ModSource,
  ModType,
} from "../../../intefaces";
import { useContext, useEffect, useRef, useState } from "react";
import { mapLimit } from "../../../mapLimit";
import { filterIdentifiedMods, filterMods } from "../../../modpackModSearch";
import { uploadedModCard } from "../../../uploadedMods";
import { getMod, getModUpdate, identifyUnknownMods } from "../../../tools";
import Mod from "../Mod";
import { ModpackEmptySearch, ModpackSearchBar } from "../ModpackSearchBar";
import { useTranslation } from "react-i18next";
import CircularProgress from "../../core/CircularProgress";

import Button from "../../core/Button";
import CancelButton from "../../core/CancelButton";
import BrokenModpackNotice from "../BrokenModpackNotice";
import UnknownModUploads from "../UnknownModUploads";
import { useAccountInfo } from "../../../useAccountInfo";
import { MdCloudUpload, MdPermIdentity, MdUpdate } from "react-icons/md";

type ModpackViewProps = LocalModpack & {
  /** Set by openers that pushed this view, so there is a page to return to. */
  showBack?: boolean;
};

/** What is shown below the header: the installed mods, or one of the tools. */
type PackView = "mods" | "updates" | "identify" | "uploads";

const PLACEHOLDER_MOD: IMod = {
  autoinstallable: false,
  deleteable: false,
  description: "-",
  downloadCount: 0,
  id: "-",
  modIconUrl:
    "https://github.com/QuadrantMC/quadrant/raw/next/public/logo.svg",
  downloadable: false,
  name: "-",
  source: ModSource.Online,
  thumbnailUrls: [],
  url: "",
  modType: ModType.Mod,
  license: "-",
  showPreviousVersion: false,
  slug: "-",
  version: "",
  dateModified: "",
  newVersion: null,
  modpack: "",
  selectable: false,
  selectUrl: null,
};

// Provider requests in flight at once; a big pack would otherwise fire one per
// mod and trip the providers' rate limits.
const FETCH_CONCURRENCY = 6;

export default function ModpackView({ showBack, ...modpack }: ModpackViewProps) {
  const context = useContext(ContentContext);
  const localMods = modpack.mods;
  const [mods, setMods] = useState<IMod[]>([]);
  const [updates, setUpdates] = useState<IMod[]>([]);
  const [toIdentify, setToIdentify] = useState<FetchedIdentifiedMod[]>([]);
  const [view, setView] = useState<PackView>("mods");
  const showUpdates = view === "updates";
  const showIdentify = view === "identify";
  const showUploads = view === "uploads";
  const closeView = (closed: PackView) =>
    setView((current) => (current === closed ? "mods" : current));
  const [searchQuery, setSearchQuery] = useState("");
  // Read only for a pack with something to upload.
  const canUploadMods =
    useAccountInfo(modpack.unknownMods)?.can_upload_mods === true;
  const updatesRequest = useRef(0);
  const loadMods = async (isCancelled: () => boolean) => {
    if (!localMods || localMods.length === 0) {
      setMods([PLACEHOLDER_MOD]);
      return;
    }

    const fetchedMods = await mapLimit(
      localMods,
      FETCH_CONCURRENCY,
      async (mod) => {
        if (isCancelled()) {
          return null;
        }
        if (mod.source === ModSource.Quadrant) {
          return uploadedModCard(mod, modpack.name, true);
        }
        try {
          return await getMod(
            {
              id: mod.id,
              deletable: true,
              downloadable: false,
              modpack: modpack.name,
              modLoader: modpack.modLoader,
              versionTarget: "",
              showPreviousVersion: false,
              selectable: false,
              selectUrl: null,
            },
            mod.source,
          );
        } catch (error) {
          console.error("Failed to retrieve mod:", error);
          return null;
        }
      },
    );

    if (isCancelled()) {
      return;
    }
    const validMods = fetchedMods.filter((mod): mod is IMod => mod !== null);

    if (validMods.length === 0) {
      setMods([PLACEHOLDER_MOD]);
      return;
    }

    validMods.sort((a, b) => b.downloadCount - a.downloadCount);
    setMods(validMods);
  };

  const checkForUpdates = async () => {
    const request = ++updatesRequest.current;
    setUpdates([]);
    // Only provider mods have newer versions to look for.
    const normalMods: IMod[] = JSON.parse(
      JSON.stringify(mods.filter((mod) => mod.source !== ModSource.Quadrant)),
    );
    const fetchedUpdates = await mapLimit(
      normalMods,
      FETCH_CONCURRENCY,
      async (mod) => {
        if (request !== updatesRequest.current) {
          return null;
        }
        try {
          return await getModUpdate(
            mod,
            modpack.version,
            modpack.modLoader,
            modpack.name,
          );
        } catch (e) {
          console.error("Error while checking for updates: " + e);
          return null;
        }
      },
    );
    if (request !== updatesRequest.current) {
      return;
    }

    const newUpdates = fetchedUpdates.filter(
      (update): update is IMod => update !== null,
    );
    newUpdates.sort((a, b) => b.downloadCount - a.downloadCount);

    setUpdates(newUpdates);
    if (newUpdates.length === 0) {
      closeView("updates");
    }
  };

  const getIdentifiedMods = async (isCancelled: () => boolean) => {
    const newMods = await identifyUnknownMods(modpack.name);
    const newFetchedMods: FetchedIdentifiedMod[] = [];
    for (const mod of newMods) {
      if (isCancelled()) {
        return;
      }
      const proposed = await getMod(
        {
          deletable: false,
          id: mod.installed_mod.id,
          downloadable: false,
          showPreviousVersion: false,
          versionTarget: "",
          selectable: true,
          selectUrl: mod.installed_mod.downloadUrl,
          modLoader: modpack.modLoader,
          modpack: modpack.name,
        },
        mod.installed_mod.source,
      );
      const existing = newFetchedMods.find(
        (fetched) => fetched.fileName === mod.file_name,
      );
      if (existing) {
        existing.proposedMods.push(proposed);
      } else {
        newFetchedMods.push({
          proposedMods: [proposed],
          fileName: mod.file_name,
        });
      }
    }
    if (isCancelled()) {
      return;
    }
    if (newFetchedMods.length === 0) {
      closeView("identify");
    }
    setToIdentify(newFetchedMods);
  };

  const { t } = useTranslation();
  // The cards belong to one pack's contents, so a different pack or a changed
  // mod list must refetch them. Keyed by content rather than array identity:
  // the parent re-reads the packs on every folder event.
  const modsSignature = (localMods ?? [])
    .map((mod) => `${mod.source}:${mod.id}`)
    .join(",");
  // Toggling Update or Identify only changes which view is shown, so these
  // effects must not depend on those flags: that refetched every mod.
  useEffect(() => {
    let cancelled = false;
    setMods([]);
    loadMods(() => cancelled).catch((e) => console.error(e));
    return () => {
      cancelled = true;
    };
  }, [modpack.name, modsSignature]);

  useEffect(() => {
    if (!showIdentify) {
      setToIdentify([]);
      return;
    }
    let cancelled = false;
    getIdentifiedMods(() => cancelled).catch((e) => console.error(e));
    return () => {
      cancelled = true;
    };
  }, [modpack.name, showIdentify]);

  useEffect(() => {
    setSearchQuery("");
  }, [modpack.name]);

  useEffect(() => {
    if (!showUpdates) {
      updatesRequest.current++;
      setUpdates([]);
    }
  }, [showUpdates]);

  const hasLocalMods = (localMods?.length ?? 0) > 0;
  const isPlaceholderOnly = mods.length === 1 && mods[0] === PLACEHOLDER_MOD;
  const realMods = isPlaceholderOnly ? [] : mods;
  const isSearching = searchQuery.trim().length > 0;
  const filteredMods = filterMods(realMods, searchQuery);
  const filteredUpdates = filterMods(updates, searchQuery);
  const filteredToIdentify = filterIdentifiedMods(toIdentify, searchQuery);

  const matchCount = showIdentify
    ? toIdentify.length > 0
      ? { shown: filteredToIdentify.length, total: toIdentify.length }
      : undefined
    : showUpdates
      ? updates.length > 0
        ? { shown: filteredUpdates.length, total: updates.length }
        : undefined
      : realMods.length > 0
        ? { shown: filteredMods.length, total: realMods.length }
        : undefined;

  const modCount =
    showUpdates && updates.length > 0
      ? updates.filter((mod) => mod.downloadable === true).length
      : realMods.length;

  return (
    <div className="w-auto p-4 rounded-4xl flex flex-1 flex-col">
      <ModpackViewContext.Provider
        value={{
          removeMod: async (id: string) => {
            let newToIdentify = [...toIdentify];
            newToIdentify = newToIdentify.filter(
              (mod) =>
                mod.proposedMods.filter((mod) => mod.id === id).length === 0,
            );
            setToIdentify(newToIdentify);
            if (newToIdentify.length === 0) {
              closeView("identify");
            }
          },
        }}
      >
        <div className="bg-slate-700 p-4 flex align-middle rounded-4xl mt-2 mb-5 w-full font-bold items-center justify-center ">
          {showBack && (
            <CancelButton
              onClick={() => void context.back()}
              className="self-center!"
            />
          )}
          <div className="flex flex-1 min-w-0 flex-wrap items-center justify-center gap-x-4 gap-y-2">
            <p className="text-center ">
              {modpack.name} | {modpack.modLoader} | {modpack.version} |{" "}
              {t("modCount", { amount: modCount })}{" "}
              {modpack.lastSynced > 0 && (
                <>
                  |{" "}
                  {t("localSyncDate", {
                    date: new Intl.DateTimeFormat(quadrantLocale.language, {
                      weekday: "short",
                      day: "2-digit",
                      month: "2-digit",
                      year: "2-digit",
                      hour: "2-digit",
                      minute: "2-digit",
                      hour12: false,
                    }).format(new Date(modpack.lastSynced)),
                  })}
                </>
              )}
            </p>
            <Button
              disabled={!!modpack.manifestError}
              onClick={() => {
                if (showUpdates) {
                  setView("mods");
                  return;
                }
                setView("updates");
                // Not awaited: a pending button ignores clicks, and the user
                // must be able to hide the view while the checks still run.
                checkForUpdates().catch(console.error);
              }}
              className="bg-blue-600 hover:bg-blue-700 w-fit px-4 flex items-center shrink-0 whitespace-nowrap"
            >
              {t("update")}
              <MdUpdate className="w-6 ml-2 h-6"></MdUpdate>
            </Button>
            {modpack.unknownMods && (
              <Button
                onClick={async () => {
                  // The [showIdentify] effect runs identification; calling it
                  // here too fingerprinted every unknown jar twice.
                  setView(showIdentify ? "mods" : "identify");
                }}
                className="bg-slate-800 px-4 hover:bg-slate-600 w-fit flex items-center shrink-0 whitespace-nowrap"
              >
                {t("identifyUnknownMods")}
                <MdPermIdentity className="w-6 ml-2 h-6"></MdPermIdentity>
              </Button>
            )}
            {/* Kept while the panel is open: uploading the last file clears
                the pack's unknown flag, and the panel must stay closable. */}
            {((modpack.unknownMods && canUploadMods) || showUploads) && (
              <Button
                disabled={!!modpack.manifestError}
                onClick={() => {
                  setView(showUploads ? "mods" : "uploads");
                }}
                className="bg-slate-800 px-4 hover:bg-slate-600 w-fit flex items-center shrink-0 whitespace-nowrap"
              >
                {t("uploadUnknownMods")}
                <MdCloudUpload className="w-6 ml-2 h-6"></MdCloudUpload>
              </Button>
            )}
          </div>
        </div>

        {modpack.manifestError && (
          <BrokenModpackNotice error={modpack.manifestError} />
        )}
        {!showUploads && (hasLocalMods || showIdentify) && (
          <ModpackSearchBar
            value={searchQuery}
            onChange={setSearchQuery}
            matchCount={matchCount}
            className="mb-4 ml-2 mr-4"
          />
        )}
        {showUploads ? (
          <UnknownModUploads key={modpack.name} modpack={modpack.name} />
        ) : showIdentify ? (
          toIdentify.length == 0 ? (
            <div className="bg-slate-800 w-full center h-min p-4 rounded-4xl">
              <CircularProgress></CircularProgress>
            </div>
          ) : filteredToIdentify.length === 0 && isSearching ? (
            <ModpackEmptySearch
              query={searchQuery}
              onClear={() => setSearchQuery("")}
              className="mr-4 ml-2 mb-12"
            />
          ) : (
            <>
              {filteredToIdentify.map((mod) => {
                return (
                  <div
                    key={mod.fileName}
                    className="bg-slate-800 rounded-4xl p-4 my-2"
                  >
                    <h1 className="font-bold wrap-anywhere">{mod.fileName} -&gt;</h1>
                    <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4 w-full mt-8">
                      {mod.proposedMods.map((proposed) => {
                        return (
                          <Mod
                            key={proposed.source + proposed.id}
                            className=""
                            mod={proposed}
                            modpack={modpack.name}
                          ></Mod>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </>
          )
        ) : !showUpdates ? (
          mods.length == 0 ? (
            <div className="bg-slate-800 w-full center h-min p-4 rounded-4xl">
              <CircularProgress></CircularProgress>
            </div>
          ) : !isPlaceholderOnly && filteredMods.length === 0 && isSearching ? (
            <ModpackEmptySearch
              query={searchQuery}
              onClear={() => setSearchQuery("")}
              className="mr-4 ml-2 mb-12"
            />
          ) : (
            <div className="bg-slate-800 p-4 rounded-4xl mr-4 ml-2 mb-12 grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4 gap-4">
              {(isPlaceholderOnly ? mods : filteredMods).map((mod) => {
                return (
                  <Mod
                    key={mod.source + mod.id}
                    className=" "
                    mod={mod}
                    modpack={modpack.name}
                  ></Mod>
                );
              })}
            </div>
          )
        ) : updates.length == 0 ? (
          <div className="bg-slate-800 w-full center h-min p-4 rounded-4xl">
            <CircularProgress></CircularProgress>
          </div>
        ) : filteredUpdates.length === 0 && isSearching ? (
          <ModpackEmptySearch
            query={searchQuery}
            onClear={() => setSearchQuery("")}
            className="mr-4 ml-2 mb-12"
          />
        ) : (
          <div className="bg-slate-800 p-4 rounded-4xl mr-4 ml-2 mb-12 grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4 gap-4">
            {filteredUpdates.map((mod) => {
              return (
                <Mod
                  key={mod.source + mod.id}
                  className=" "
                  mod={mod}
                  modpack={modpack.name}
                ></Mod>
              );
            })}
          </div>
        )}
      </ModpackViewContext.Provider>
    </div>
  );
}
