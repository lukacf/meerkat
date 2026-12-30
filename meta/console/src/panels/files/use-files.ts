import React from "react";
import {
  fileMessage, filesClient, sameRevision, type FileRevision, type FilePage, type FileGrant, type FileVersion, type FileUsage,
} from "../../lib/files";

export type Api = ReturnType<typeof filesClient>;
export type View = {
  file?: FileRevision;
  after?: FileRevision;
  previous?: View;
};
type Projection = {
  item?: FileVersion;
  page: FilePage;
  grants?: FileGrant[];
  usage?: FileUsage;
};
type Read = { view: View; data?: Projection; error?: string };

async function project(api: Api, view: View, signal: AbortSignal): Promise<Projection> {
  if (!view.file) {
    const [page, usage] = await Promise.all([api.list(view.after, signal), api.usage(signal)]);
    return { page, usage };
  }
  const item = await api.stat(view.file, signal);
  if (!sameRevision(item.file, view.file)) throw new Error("Revision mismatch");
  const [page, access] = await Promise.all([
    api.versions(item.file, view.after, signal),
    item.can_manage_grants ? api.grants(item.file, signal) : undefined,
  ]);
  return { item, page, grants: access?.grants };
}

function firstExpiry(data: Projection): number {
  let at = Infinity;
  const observe = (item: FileVersion) => {
    at = Math.min(at, item.expires_at_ms ?? Infinity, item.access_expires_at_ms ?? Infinity);
  };
  if (data.item) observe(data.item);
  data.page.files.forEach(observe);
  data.grants?.forEach(grant => { at = Math.min(at, grant.expires_at_ms); });
  return at;
}

// A single read owns the entire projection. Clear it on denial, expiry,
// backgrounding, or navigation, even if another request is still in flight.
export function useFiles(api: Api, view: View) {
  const [read, setRead] = React.useState<Read>();
  React.useEffect(() => {
    let active: AbortController;
    let timer: ReturnType<typeof setTimeout>;
    let expiry: ReturnType<typeof setTimeout>;
    function clear() {
      clearTimeout(timer);
      clearTimeout(expiry);
      active?.abort();
    }
    async function refresh(hide = true) {
      if (hide) {
        clear();
        setRead(undefined);
      }
      if (document.hidden) return;
      active = new AbortController();
      const { signal } = active;
      try {
        const data = await project(api, view, signal);
        if (signal.aborted) return;
        clearTimeout(expiry);
        const remaining = firstExpiry(data) - Date.now();
        if (remaining <= 0) {
          setRead({ view, error: "File access expired. Refresh Files to check current access." });
          return;
        }
        setRead({ view, data });
        // Keep the hard expiry armed even if a background read is slow.
        if (remaining <= 2147483647) expiry = setTimeout(reset, remaining);
        if (remaining > 30000) timer = setTimeout(() => void refresh(false), 30000);
      } catch (error) {
        if (!signal.aborted) {
          clear();
          setRead({ view, error: fileMessage(error) });
        }
      }
    }
    const reset = () => void refresh();
    reset();
    window.addEventListener("focus", reset);
    document.addEventListener("visibilitychange", reset);
    return () => {
      clear();
      window.removeEventListener("focus", reset);
      document.removeEventListener("visibilitychange", reset);
    };
  }, [api, view]);
  return read?.view === view ? read : undefined;
}
