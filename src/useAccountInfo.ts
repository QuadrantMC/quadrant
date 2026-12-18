/** @format */

import { useEffect, useState } from "react";
import { listen } from "./desktop";
import { AccountInfo } from "./intefaces";
import { getAccountInfo } from "./tools";

/**
 * The signed-in account, re-read on `recheckAccountToken` (sign-in,
 * sign-out). `null` while signed out, while loading, in builds without
 * Quadrant ID, and while `enabled` is false, which skips the request.
 */
export function useAccountInfo(enabled = true): AccountInfo | null {
  const [account, setAccount] = useState<AccountInfo | null>(null);
  useEffect(() => {
    if (!enabled) {
      setAccount(null);
      return;
    }
    let cancelled = false;
    let request = 0;
    let unlisten: (() => void) | undefined;
    const load = async () => {
      const current = ++request;
      let info: AccountInfo | null = null;
      try {
        info = await getAccountInfo();
      } catch {
        // Signed out, or a build without Quadrant ID.
      }
      if (!cancelled && current === request) {
        setAccount(info);
      }
    };
    const effect = async () => {
      const stop = await listen("recheckAccountToken", () => void load());
      if (cancelled) {
        stop();
        return;
      }
      unlisten = stop;
      await load();
    };
    effect().catch(console.error);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [enabled]);
  return account;
}
