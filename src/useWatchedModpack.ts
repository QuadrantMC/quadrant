/** @format */

import { useEffect, useState } from "react";
import type { LocalModpack } from "./intefaces";
import { watchModpacks } from "./modpackWatch";
import { getMinecraftFolder, getModpacks } from "./tools";

/**
 * A modpack, read again whenever the packs change on disk: the one `shown`
 * names, which stays as last read once it is gone, or without `shown` the
 * applied one.
 */
export function useWatchedModpack(
  shown?: LocalModpack,
): LocalModpack | undefined {
  const [modpack, setModpack] = useState(shown);
  const name = shown?.name;
  useEffect(() => {
    let cancelled = false;
    let requestId = 0;
    const updateModpack = async () => {
      const currentRequest = ++requestId;
      const found = (await getModpacks(false)).find((candidate) =>
        name === undefined ? candidate.isApplied : candidate.name === name,
      );
      if (
        !cancelled &&
        currentRequest === requestId &&
        (found || name === undefined)
      ) {
        setModpack(found);
      }
    };
    let unwatch: (() => void) | undefined;
    const effect = async () => {
      await updateModpack();
      if (cancelled) return;

      const stop = await watchModpacks(await getMinecraftFolder(false), () => {
        if (!cancelled) {
          void updateModpack().catch(console.error);
        }
      });
      if (cancelled) {
        stop();
      } else {
        unwatch = stop;
      }
    };
    effect().catch((error) => console.error(error));

    return () => {
      cancelled = true;
      unwatch?.();
    };
  }, [name]);
  return modpack;
}
