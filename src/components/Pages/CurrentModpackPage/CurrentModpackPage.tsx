/** @format */

import ModpackView from "../../shared/Pages/ModpackView";
import { motion } from "motion/react";
import { useWatchedModpack } from "../../../useWatchedModpack";

export default function CurrentModpackPage() {
  const currentModpack = useWatchedModpack();

  return (
    <>
      <motion.div
        initial={{ y: 24, opacity: 0 }}
        animate={{ y: 0, opacity: 1 }}
        exit={{ y: 24, opacity: 0 }}
        className="transform-gpu [backface-visibility:hidden] [will-change:transform,opacity]"
      >
        {currentModpack !== undefined ? (
          <ModpackView
            key={currentModpack.name}
            isApplied={currentModpack.isApplied}
            lastSynced={currentModpack.lastSynced}
            modLoader={currentModpack.modLoader}
            mods={currentModpack.mods}
            name={currentModpack.name}
            version={currentModpack.version}
            unknownMods={currentModpack.unknownMods}
            manifestError={currentModpack.manifestError}
          ></ModpackView>
        ) : (
          <div>-</div>
        )}
      </motion.div>
    </>
  );
}
