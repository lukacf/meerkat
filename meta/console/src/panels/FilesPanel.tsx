import React from "react";
import {
  Button, EntityLink, PanelBody, PanelHeader, PanelShell, SearchField,
} from "../../../packages/console-components/src/panel-kit";
import {
  fileMessage, filesClient, sameRevision, type FilePage, type FileRevision, type FileScope, type FileUsage, type FileVersion,
} from "../lib/files";
import { CopyButton } from "../../../packages/console-components/src/copy-button";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";
import { ConfirmAction } from "./ConfirmAction";
import { SendToAgent } from "./files/SendToAgent";
import { Access, identity, type Change, type Team } from "./files/Access";
import { useFiles, type View } from "./files/use-files";
import "./files/files.css";

type Props = FileScope & Team & { writable: boolean; sendScope?: string | null; openOrder?: (id: string) => void };
type Progress = { done: number; total: number; verifying?: boolean };
type Transfer = Progress & { label: string };
type Picker = (options: { suggestedName: string }) => Promise<FileSystemFileHandle>;

function size(bytes: number | null) {
  if (bytes == null) return "Unmeasured";
  let value = bytes;
  for (const unit of ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]) {
    if (value < 1024 || unit === "PiB") return `${value.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${unit}`;
    value /= 1024;
  }
}

const Storage = React.memo(function Storage({ usage }: { usage: FileUsage }) {
  if (usage === "unreadable") return <p role="status">Storage usage · UNREADABLE</p>;
  return (
    <dl className="files-storage" aria-label="Storage usage">
      <div><dt>Logical</dt><dd>{size(usage.logical_bytes)}</dd></div>
      <div><dt>Physical</dt><dd>{size(usage.physical_bytes)}</dd></div>
      <div><dt>Pending uploads</dt><dd>{size(usage.pending_bytes)}</dd></div>
      <div><dt>Reclaimable</dt><dd>{size(usage.reclaimable_bytes)}</dd></div>
    </dl>
  );
});

function LinkList({ label, refs, open }: { label: string; refs?: FileRevision[]; open: (file: FileRevision) => void }) {
  if (!refs?.length) return null;
  return <section>
    <h4>{label}</h4>
    {refs.map(file => (
      <button type="button" className="files-row" key={JSON.stringify(file)} onClick={() => open(file)}>
        <span>{file.artifact_id}<small>{file.realm}</small></span>
        <span>v{file.revision}</span>
      </button>
    ))}
  </section>;
}

function RecordDetails({ item, open, openOrder }: { item: FileVersion; open: (file: FileRevision) => void; openOrder?: Props["openOrder"] }) {
  return <>
    <section>
      <h4>File details</h4>
      <dl className="files-attributes">
        <dt>Owner</dt><dd>{identity(item.owner)}</dd>
        <dt>Source</dt><dd>{item.origin}</dd>
        <dt>Created</dt><dd>{new Date(item.created_at_ms).toLocaleString()}</dd>
        <dt>Expires</dt><dd>{item.expires_at_ms == null ? "No expiry set" : new Date(item.expires_at_ms).toLocaleString()}</dd>
        <dt>Claimed type</dt><dd>{item.media_type}</dd>
        <dt>Detected type</dt><dd>{item.detected_media_type ?? "Unknown"}</dd>
        {item.work_item_id && <><dt>Work item</dt><dd><EntityLink kind="work-item" id={item.work_item_id}>{item.work_item_id}</EntityLink></dd></>}
        {item.work_order_id && <><dt>Work order</dt><dd>{openOrder
          ? <button type="button" className="cc-link cc-link--button" onClick={() => openOrder(item.work_order_id)}>{item.work_order_id}</button>
          : item.work_order_id}</dd></>}
      </dl>
      <div className="files-reference">
        <strong>Private file reference</strong>
        <CopyButton text={JSON.stringify(item.file)} label="Copy private file reference" />
        <code>{JSON.stringify(item.file)}</code>
        <small>Sharing this reference alone grants no access.</small>
      </div>
      <details>
        <summary>Technical details</summary>
        <dl className="files-attributes">
          <dt>Bytes</dt><dd>{item.size_bytes.toLocaleString()}</dd>
          <dt>SHA-256</dt><dd><code>{item.sha256}</code></dd>
        </dl>
      </details>
    </section>
    <LinkList label="Source versions" refs={item.sources} open={open} />
    <LinkList label="Derived files" refs={item.derived} open={open} />
  </>;
}

const Rows = React.memo(function Rows({ page, view, open, navigate }: {
  page: FilePage; view: View; open: (file: FileRevision) => void; navigate: (view: View) => void;
}) {
  const [query, setQuery] = React.useState("");
  // Prepare names and localized labels once per authorized page. Typing
  // only changes which buttons are visible.
  const entries = React.useMemo(() => page.files.map(item => {
    const current = view.file && sameRevision(item.file, view.file);
    return {
      name: item.filename.toLocaleLowerCase(),
      button: <button type="button" className="files-row" key={JSON.stringify(item.file)}
        aria-current={current ? "true" : undefined} disabled={current} onClick={() => open(item.file)}>
        <span>
          <strong><bdi>{item.filename}</bdi></strong>
          <small>{item.owner.id} · {new Date(item.created_at_ms).toLocaleString()}</small>
        </span>
        <span>v{item.file.revision}<small>{size(item.size_bytes)}</small></span>
      </button>,
    };
  }), [page.files, view.file, open]);
  const filter = query.trim().toLocaleLowerCase();
  const rows = filter ? entries.filter(entry => entry.name.includes(filter)) : entries;
  const previous = view.previous;
  return (
    <section>
      {view.file ? <h4>Versions</h4> : <SearchField label="Filter this page by name" placeholder="Filter this page by name"
        value={query} onChange={setQuery} />}
      {rows.length === 0
        ? <p role="status">{filter ? "No matching files on this page." : "No files to show."}</p>
        : !view.file && <p role="status">
          {filter && `${rows.length} of `}{entries.length} {entries.length === 1 ? "file" : "files"} on this page
        </p>}
      {rows.map(entry => entry.button)}
      <div className="files-actions">
        {view.after && <Button size="sm" onClick={() => navigate({ file: view.file })}>First page</Button>}
        {previous?.after && <Button size="sm" onClick={() => navigate(previous)}>Previous page</Button>}
        {page.next_cursor && <Button size="sm" onClick={() => navigate({ file: view.file, after: page.next_cursor, previous: view })}>Next page</Button>}
      </div>
    </section>
  );
});

function Upload({ head, onCancel, send }: {
  head?: FileRevision;
  onCancel: () => void;
  send: (input: File, expires?: number) => void;
}) {
  const title = React.useId();
  const input = React.useRef<HTMLInputElement>(null);
  const dialog = useModalDialog(input);
  const [expiry, setExpiry] = React.useState("");
  const expires = expiry ? new Date(expiry).getTime() : undefined;
  const invalid = expires !== undefined && !(expires > Date.now());
  return (
    <dialog ref={dialog} className="console-confirm files-share" aria-labelledby={title} onCancel={onCancel}>
      <h3 id={title}>{head ? "Upload new version" : "Upload file"}</h3>
      <form onSubmit={event => {
        event.preventDefault();
        const file = input.current?.files?.[0];
        if (file && (expires === undefined || expires > Date.now())) send(file, expires);
      }}>
        <label>Choose file<input type="file" required ref={input} /></label>
        <label>Expires at (optional, local time)
          <input type="datetime-local" value={expiry} onChange={event => setExpiry(event.target.value)} />
        </label>
        {invalid && <p role="alert">Choose a future time.</p>}
        <div className="cc-btn-row">
          <Button onClick={onCancel}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={invalid}>Start upload</Button>
        </div>
      </form>
    </dialog>
  );
}

function Delete({ item, onDelete }: { item: FileVersion; onDelete: () => void }) {
  const [confirm, setConfirm] = React.useState(false);
  return <section>
    <Button variant="danger" onClick={() => setConfirm(true)}>Delete version</Button>
    {confirm && <ConfirmAction title="Delete version" testId="files-delete"
      description={`Delete version ${item.file.revision} of “${item.filename}”? This removes access to this version. Copies already delivered cannot be recalled.`}
      onCancel={() => setConfirm(false)} onConfirm={() => {
        setConfirm(false);
        onDelete();
      }} />}
  </section>;
}

export function FilesPanel({ writable, sendScope, openOrder, agents, launchMob, baseUrl, callerScope, callerForRequest, reportFailure }: Props) {
  const api = React.useMemo(() => filesClient({ baseUrl, callerScope, callerForRequest, reportFailure }),
    [baseUrl, callerScope, callerForRequest, reportFailure]);
  const [view, setView] = React.useState<View>({});
  const read = useFiles(api, view);
  const { item, page, grants, usage } = read?.data ?? {};
  const [upload, setUpload] = React.useState<{ head?: FileRevision }>();
  const body = React.useRef<HTMLDivElement>(null);
  const task = React.useRef<AbortController>(null);
  const [busy, setBusy] = React.useState(false);
  const [transfer, setTransfer] = React.useState<Transfer>();
  const [notice, setNotice] = React.useState<{ text: string; error?: boolean }>();
  const picker = (window as Window & { showSaveFilePicker?: Picker }).showSaveFilePicker;
  React.useEffect(() => () => {
    task.current?.abort();
    task.current = null;
  }, [api]);

  // Remember cursors only. Returning from details still requires a new read.
  const lastList = React.useRef<View>({});
  const navigate = React.useCallback((next: View) => {
    if (!next.file) lastList.current = next;
    setView(next);
    setNotice(undefined);
    if (body.current) body.current.scrollTop = 0;
  }, []);
  const open = React.useCallback((file: FileRevision) => navigate({ file }), [navigate]);

  async function run(action: (signal: AbortSignal) => Promise<View>, receipt: string) {
    if (task.current) return;
    const request = new AbortController();
    task.current = request;
    setBusy(true);
    setNotice(undefined);
    try {
      const next = await action(request.signal);
      if (task.current !== request) return;
      navigate(next);
      setNotice({ text: receipt });
    } catch (error) {
      if (task.current !== request) return;
      if (!(error instanceof DOMException && error.name === "AbortError")) {
        setNotice({ text: fileMessage(error), error: true });
        setView({ ...view });
      }
    } finally {
      if (task.current === request) {
        task.current = null;
        setBusy(false);
        setTransfer(undefined);
      }
    }
  }

  const change: Change = (operation, receipt, deleted) => {
    if (!item || !writable) return;
    void run(async signal => {
      await operation(signal);
      return deleted ? {} : { file: item.file };
    }, receipt);
  };
  const progress = (label: string) => (done: number, total: number, verifying?: boolean) =>
    setTransfer({ label, done, total, verifying });
  function send(input: File, expires?: number) {
    if (!writable || !upload) return;
    setUpload(undefined);
    void run(async signal => {
      const update = progress("Uploading");
      update(0, input.size);
      const saved = await api.send(input, upload.head, update, signal, expires);
      return { file: saved.file };
    }, "Upload complete.");
  }
  function save(selected: FileVersion) {
    if (!picker) return;
    void run(async signal => {
      const handle = await picker.call(window, { suggestedName: selected.filename });
      signal.throwIfAborted();
      const update = progress("Downloading");
      update(0, selected.size_bytes);
      await api.save(selected, await handle.createWritable(), update, signal);
      return { ...view };
    }, "Download verified.");
  }

  return (
    <PanelShell className="files-panel" testId="files-panel" ariaLabel="Files">
      <PanelHeader title="Files" subtitle={writable ? "Versions, access and storage" : "Read only"}
        actions={<>
          {view.file && <Button disabled={busy} onClick={() => navigate(lastList.current)}>All files</Button>}
          <Button disabled={busy} onClick={() => navigate({ ...view })}>Refresh</Button>
          {writable && !view.file && <Button variant="primary" disabled={busy} onClick={() => setUpload({})}>Upload</Button>}
        </>} />
      <PanelBody scrollRef={body} className="files-body">
        {writable && upload && <Upload head={upload.head} onCancel={() => setUpload(undefined)} send={send} />}
        {notice && <p role={notice.error ? "alert" : "status"}>{notice.text}</p>}
        {transfer && <div className="files-transfer">
          <span role="status">{transfer.verifying ? "Verifying…" : transfer.label} · {size(transfer.done)} / {size(transfer.total)}</span>
          <progress aria-label={transfer.label} value={transfer.done} max={transfer.total || 1} />
          {!transfer.verifying && <Button size="sm" onClick={() => task.current?.abort()}>Cancel transfer</Button>}
        </div>}
        {!read && <p role="status">Checking access…</p>}
        {read?.error && <>
          <p role="alert">{read.error}</p>
          {view.after && <Button size="sm" disabled={busy} onClick={() => navigate({ file: view.file })}>First page</Button>}
        </>}
        {page && <fieldset disabled={busy} className="files-content" key={JSON.stringify([view.file, view.after])}>
          {usage && <Storage usage={usage} />}
          {item && <>
            <h3><bdi>{item.filename}</bdi></h3>
            <p>Version {item.file.revision} · {size(item.size_bytes)}</p>
            <div className="files-actions">
              {item.rights.includes("read") && (picker
                ? <Button variant="primary" onClick={() => save(item)}>Download</Button>
                : <small>Downloads require a browser with file system access or the Files SDK.</small>)}
              {writable && item.can_create_version && <Button onClick={() => setUpload({ head: item.file })}>Upload new version</Button>}
            </div>
            <RecordDetails item={item} open={open} openOrder={openOrder} />
            <Access item={item} grants={grants} writable={writable} api={api} agents={agents} launchMob={launchMob} change={change} />
          </>}
          {item && writable && sendScope && item.rights.includes("read") &&
            <SendToAgent item={item} api={api} agents={agents} launchMob={launchMob} scope={sendScope} />}
          <Rows page={page} view={view} open={open} navigate={navigate} />
          {item?.can_delete && writable && <Delete item={item} onDelete={() => change(signal => api.delete(item.file, signal), "Version deleted.", true)} />}
        </fieldset>}
      </PanelBody>
    </PanelShell>
  );
}
