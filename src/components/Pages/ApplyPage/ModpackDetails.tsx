/** @format */

import type { LocalModpack } from "../../../intefaces";
import { useWatchedModpack } from "../../../useWatchedModpack";
import ModpackView from "../../shared/Pages/ModpackView";

/** A modpack opened from its card, kept current while it is open. */
export default function ModpackDetails({ modpack }: { modpack: LocalModpack }) {
  return <ModpackView {...(useWatchedModpack(modpack) ?? modpack)} showBack />;
}
