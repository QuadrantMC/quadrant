/** @format */

import { useEffect, useState } from "react";
import { ownUploadHashes } from "./tools";

const NONE: ReadonlySet<string> = new Set();

/**
 * The SHA-512s of the signed-in account's uploads, read once when `needed`.
 * Empty until read, when signed out, or when they can't be read, so reviews
 * name every uploaded file until they know better.
 */
export function useOwnUploadHashes(needed: boolean): ReadonlySet<string> {
  const [hashes, setHashes] = useState<ReadonlySet<string>>(NONE);
  useEffect(() => {
    if (!needed) {
      return;
    }
    let cancelled = false;
    ownUploadHashes()
      .then((found) => {
        if (!cancelled) {
          setHashes(found);
        }
      })
      .catch(console.error);
    return () => {
      cancelled = true;
    };
  }, [needed]);
  return hashes;
}
