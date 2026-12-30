// Records (L1): the filter bar (server filters by agent or team, scope,
// status and space; client refinements by text, kind and trust over the
// records the console has read) and three views of the same records: List
// (grouped by scope when nothing narrows it), Timeline (day groups on a
// spine, versions linked) and Clusters (one tile per kind).

import React from "react";
import { RangePager, pageRange } from "../../../../packages/console-components/src/panel-kit/page-controls";

import type { MemoryPanelRecord, MemoryRecordKind } from "../../types";
import {
  AgentName,
  Button,
  EmptyState,
  FilterBar,
  KitGlyph,
  LoadingState,
  Notice,
  RowList,
  SearchField,
  SectionHeader,
  SegmentedControl,
  SelectField,
  Toolbar,
  TrustLadder,
  cx,
  plural,
  type SelectOption,
} from "./kit";
import {
  DEAD_INJECTION_THRESHOLD,
  groupRecordsByScope,
  hasActiveFilter,
  realmOfRecord,
  sortRecordsByUtility,
  type MemoryPageProblem,
  type MemoryRecordDetail,
  type MemoryRecordsFilter,
  type RecordsListView,
} from "./model";
import { MemoryRecordRow, kindGlyph, useNameOf } from "./parts";
import { RecordsClusters } from "./records-clusters";
import { RecordsTimeline } from "./records-timeline";
import {
  MEMORY_KINDS,
  hasRefinement,
  recordMatchesText,
  recordChangedAt,
  trustLevel,
  type RecordsRefinement,
} from "./viz-model";
import { STATUS_WORD, kindLabel, realmSpaceName, scopeHeading } from "./words";

export type RecordsView = "list" | "timeline" | "clusters";

const SCOPE_FILTER_OPTIONS: SelectOption[] = [
  { value: "", label: "All" },
  { value: "identity", label: "Agents" },
  { value: "mob", label: "Teams" },
  { value: "operator", label: "Operators" },
  { value: "realm", label: "Shared" },
];

const STATUS_FILTER_OPTIONS: SelectOption[] = [
  { value: "", label: "All" },
  { value: "active", label: STATUS_WORD.active },
  { value: "quarantined", label: STATUS_WORD.quarantined },
  { value: "superseded", label: STATUS_WORD.superseded },
  { value: "tombstoned", label: STATUS_WORD.tombstoned },
];

const SORT_OPTIONS: SelectOption[] = [
  { value: "recency", label: "Recent" },
  { value: "utility", label: "Least useful" },
];

const TRUST_STEPS: Array<{ level: number; label: string }> = [
  { level: 1, label: "Untrusted" },
  { level: 2, label: "Observed" },
  { level: 3, label: "Verified" },
  { level: 4, label: "Application" },
  { level: 5, label: "Operator" },
];

// Keep two ordinary server pages together. The search corpus can be
// thousands of records deep and timeline cards cost more than list rows.
const LIST_PAGE = 100;
const RESULT_PAGE = 48;
const NO_RECORDS: MemoryPanelRecord[] = [];

export interface RecordsTabProps {
  listView: RecordsListView;
  /** Every record the console has read (the base page, load-more pages
   * and the trust rules walk): the search corpus when no server filter is
   * set. */
  readRecords: ReadonlyArray<MemoryPanelRecord>;
  filter: MemoryRecordsFilter;
  onFilterEdit: (next: MemoryRecordsFilter) => void;
  onFilterApply: (next: MemoryRecordsFilter) => void;
  onFilterBlur: () => void;
  sortMode: "recency" | "utility";
  onSortMode: (mode: "recency" | "utility") => void;
  view: RecordsView;
  onView: (view: RecordsView) => void;
  refinement: RecordsRefinement;
  onRefinement: (next: RecordsRefinement) => void;
  realms: string[];
  loaded: boolean;
  pageProblem: MemoryPageProblem | null;
  pageLoading: boolean;
  appending: boolean;
  readComplete: boolean;
  recordsDenied: boolean;
  canQuery: boolean;
  detail: MemoryRecordDetail | null;
  now: number;
  onSelectRecord: (realm: string | undefined, memoryId: string) => void;
  onLoadMore: () => void;
}

export function RecordsTab(props: RecordsTabProps): React.JSX.Element {
  const {
    listView,
    readRecords,
    filter,
    sortMode,
    view,
    refinement,
    realms,
    loaded,
    pageProblem,
    pageLoading,
    appending,
    readComplete,
    recordsDenied,
    canQuery,
    detail,
    now,
    onSelectRecord,
  } = props;
  const nameOf = useNameOf();
  const multiRealm = realms.length > 1;
  const filtered = hasActiveFilter(filter);
  const [filtersOpen, setFiltersOpen] = React.useState(false);
  const filtersId = React.useId();
  const activeFilters = [filter.key, filter.scope, filter.status, filter.realm, sortMode === "utility"].filter(Boolean).length;
  const refined = hasRefinement(refinement);
  const [page, setPage] = React.useState(0);
  const root = React.useRef<HTMLDivElement>(null);
  const toolbar = React.useRef<HTMLDivElement>(null);
  const advanceAfter = React.useRef<{ count: number; keyboard: boolean } | null>(null);
  const focusNext = React.useRef(false);
  const retryFocus = React.useRef<"replace" | "append" | null>(null);
  // One pass over matching text. Each facet counts what would match if its
  // own selection was cleared, and Clusters compares all matching kinds.
  const corpus = recordsDenied ? NO_RECORDS : filtered ? listView.records : readRecords;
  const { kindCounts, trustCounts, clusterRecords, refinedRecords } = React.useMemo(() => {
    const kindCounts = new Map<MemoryRecordKind, number>();
    const trustCounts = new Map<number, number>();
    const clusterRecords: MemoryPanelRecord[] = [];
    const matches: MemoryPanelRecord[] = [];
    for (const record of corpus) {
      if (!recordMatchesText(record, refinement.text)) continue;
      const level = trustLevel(record.trust);
      const kindMatches = !refinement.kinds.length || refinement.kinds.includes(record.kind);
      const trustMatches = !refinement.trust.length || refinement.trust.includes(level);
      if (trustMatches) {
        kindCounts.set(record.kind, (kindCounts.get(record.kind) ?? 0) + 1);
        clusterRecords.push(record);
      }
      if (kindMatches) trustCounts.set(level, (trustCounts.get(level) ?? 0) + 1);
      if (refined && kindMatches && trustMatches) matches.push(record);
    }
    const refinedRecords = sortMode === "utility" ? sortRecordsByUtility(matches)
      : matches.sort((a, b) => (recordChangedAt(b) ?? 0) - (recordChangedAt(a) ?? 0));
    return { kindCounts, trustCounts, clusterRecords, refinedRecords };
  }, [corpus, refinement, refined, sortMode]);

  const toggleKind = (kind: MemoryRecordKind) =>
    props.onRefinement({
      ...refinement,
      kinds: refinement.kinds.includes(kind) ? refinement.kinds.filter((entry) => entry !== kind) : [...refinement.kinds, kind],
    });
  const toggleTrust = (level: number) =>
    props.onRefinement({
      ...refinement,
      trust: refinement.trust.includes(level) ? refinement.trust.filter((entry) => entry !== level) : [...refinement.trust, level],
    });

  // The records the Timeline and the flat list show, in display order.
  const flatRecords = recordsDenied ? NO_RECORDS : refined ? refinedRecords : listView.records;
  const pageSize = refined || view === "timeline" ? RESULT_PAGE : LIST_PAGE;
  const range = pageRange(flatRecords.length, pageSize, page);
  const visible = React.useMemo(() => flatRecords.slice(range.start, range.end), [flatRecords, range.start, range.end]);
  // Group only the visible page, so loading the next page of an unsorted
  // listing never moves entries on a page the reader already browsed.
  const groups = React.useMemo(() =>
    view === "list" && !refined && listView.mode === "grouped"
      ? range.total > 1 ? groupRecordsByScope(visible) : listView.groups
      : [], [view, refined, listView, range.total, visible]);
  const changePage = React.useCallback((next: number) => {
    setPage(next);
    const scroller = root.current?.closest(".cc-panel__body");
    // On a short pane leave the range pinned above the first new row.
    if (scroller) scroller.scrollTop = toolbar.current?.offsetHeight ?? 0;
  }, []);
  React.useLayoutEffect(() => {
    advanceAfter.current = null;
    setPage(0);
    const scroller = root.current?.closest(".cc-panel__body");
    if (scroller) scroller.scrollTop = 0;
  }, [refinement, filter, sortMode, view]);
  function focusRecord(id?: string) {
    const rows = root.current?.querySelectorAll<HTMLElement>('[data-testid^="memory-record:"]');
    const row = id ? Array.from(rows ?? []).find(r => r.dataset.testid === `memory-record:${id}`) : rows?.[0];
    const hit = row?.matches("button") ? row : row?.querySelector<HTMLButtonElement>("button");
    hit?.focus({ preventScroll: true });
    hit?.scrollIntoView?.({ block: "nearest" });
    return Boolean(hit);
  }
  React.useLayoutEffect(() => {
    if (focusNext.current) {
      focusNext.current = false;
      focusRecord();
    }
  }, [page]);
  React.useLayoutEffect(() => {
    if (appending || !advanceAfter.current) return;
    const { count, keyboard } = advanceAfter.current;
    advanceAfter.current = null;
    if (flatRecords.length <= count) return;
    // Do not steal focus from someone who moved on during a slow request.
    const active = document.activeElement;
    if (active && active !== document.body && !active.closest(".memory-load-more")) return;
    if (count > 0 && count % pageSize === 0) {
      focusNext.current = keyboard;
      changePage(count / pageSize);
    } else if (keyboard) focusRecord(flatRecords[count]?.id);
  }, [appending, flatRecords, pageSize, changePage]);
  // Both actions can temporarily leave the tab order. After a keyboard
  // retry, land on its result or the next available retry without taking
  // focus back from a reader who moved on during the request.
  React.useLayoutEffect(() => {
    if (!retryFocus.current || appending || pageLoading) return;
    const action = retryFocus.current;
    retryFocus.current = null;
    if (document.activeElement !== document.body) return;
    if (action === "replace" && !pageProblem && focusRecord()) return;
    if (action === "append" && !pageProblem) return;
    const target = root.current?.querySelector<HTMLElement>(
      pageProblem
        ? action === "replace" ? '[data-testid="memory-retry-filter"]' : '[data-testid="memory-load-more"]'
        : ".memory-refine input",
    );
    target?.focus({ preventScroll: true });
    target?.scrollIntoView?.({ block: "nearest" });
  }, [pageLoading, appending, pageProblem]);
  function loadMore(event: React.MouseEvent): void {
    retryFocus.current = event.detail === 0 ? "append" : null;
    if (range.end === flatRecords.length && view !== "clusters") {
      advanceAfter.current = { count: range.end, keyboard: event.detail === 0 };
    }
    props.onLoadMore();
  }
  const openId = detail?.record.id;
  const filterFailed = pageProblem?.operation === "replace";
  const appendFailed = pageProblem?.operation === "append";
  const empty = loaded && !pageLoading && flatRecords.length === 0;

  // The view switch rides at the end of the filter row (it wraps with it
  // in a narrow pane, where it keeps its glyphs and drops the words).
  const viewWord = (word: string) => <span className="memory-records__view-word">{word}</span>;
  const viewSwitch = (
    <SegmentedControl<RecordsView>
      className="memory-records__views"
      ariaLabel="Records view"
      value={view}
      onChange={props.onView}
      options={[
        { id: "list", label: viewWord("List"), ariaLabel: "List", title: "List", glyph: "list", testId: "memory-records-view:list" },
        { id: "timeline", label: viewWord("Timeline"), ariaLabel: "Timeline", title: "Timeline", glyph: "calendar", testId: "memory-records-view:timeline" },
        { id: "clusters", label: viewWord("Clusters"), ariaLabel: "Clusters", title: "Clusters", glyph: "clusters", testId: "memory-records-view:clusters" },
      ]}
    />
  );

  return (
    <div ref={root} className="memory-tab memory-records" data-view={view}>
      <div ref={toolbar} className="memory-records__bar">
        {/* What to load: the server's filters, the order, and the view. */}
        <div className="memory-records__row">
          {canQuery ? (
            <Toolbar testId="memory-filter" className="memory-toolbar">
              <Button
                variant="ghost"
                className="memory-toolbar__toggle"
                icon={<KitGlyph name="filter" />}
                aria-controls={filtersId}
                aria-expanded={filtersOpen}
                data-testid="memory-filter-toggle"
                onClick={() => setFiltersOpen(open => !open)}
              >
                Filters{activeFilters ? ` (${activeFilters})` : ""}
              </Button>
              <div id={filtersId} className="memory-toolbar__fields" data-expanded={filtersOpen}>
                <SearchField
                  label="Search by agent"
                  placeholder="Agent or team"
                  value={filter.key || ""}
                  testId="memory-filter-input"
                  className="memory-toolbar__agent"
                  onChange={(value) => props.onFilterEdit({ ...filter, key: value })}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && !event.nativeEvent.isComposing && event.keyCode !== 229 && !event.repeat) props.onFilterApply(filter);
                  }}
                  onBlur={() => props.onFilterBlur()}
                />
                <SelectField
                  label="Scope"
                  variant="chip"
                  value={filter.scope || ""}
                  options={SCOPE_FILTER_OPTIONS}
                  testId="memory-filter:scope"
                  className="memory-toolbar__select"
                  onChange={(value) =>
                    props.onFilterApply({ ...filter, scope: (value || undefined) as MemoryRecordsFilter["scope"] })
                  }
                />
                <SelectField
                  label="Status"
                  variant="chip"
                  value={filter.status || ""}
                  options={STATUS_FILTER_OPTIONS}
                  testId="memory-filter:status"
                  className="memory-toolbar__select"
                  onChange={(value) =>
                    props.onFilterApply({ ...filter, status: (value || undefined) as MemoryRecordsFilter["status"] })
                  }
                />
                {multiRealm ? (
                  // Realms read as spaces: the stores of state this gateway serves.
                  <SelectField
                    label="Space"
                    variant="chip"
                    value={filter.realm || ""}
                    options={[{ value: "", label: "All spaces" }, ...realms.map((realm) => ({ value: realm, label: realm }))]}
                    testId="memory-filter:realm"
                    className="memory-toolbar__select"
                    onChange={(value) => props.onFilterApply({ ...filter, realm: value || undefined })}
                  />
                ) : null}
                <SelectField
                  label="Sort"
                  variant="chip"
                  value={sortMode}
                  options={SORT_OPTIONS}
                  testId="memory-sort"
                  className="memory-toolbar__select"
                  onChange={(value) => props.onSortMode(value === "utility" ? "utility" : "recency")}
                />
                {filtered ? (
                  <Button variant="ghost" size="sm" data-testid="memory-filter-clear" onClick={() => props.onFilterApply({})}>
                    Clear filters
                  </Button>
                ) : null}
              </div>
              {viewSwitch}
            </Toolbar>
          ) : null}
          {canQuery ? null : viewSwitch}
        </div>
        {/* What to show of what is loaded: text, kind and trust, in the browser. */}
        <FilterBar
          className="memory-refine"
          ariaLabel="Refine the loaded records"
          search={{
            label: "Find in loaded records",
            placeholder: "Find in titles, descriptions and tags",
            value: refinement.text,
            testId: "memory-records-search",
            onChange: (value) => props.onRefinement({ ...refinement, text: value }),
          }}
          // No `key` on the chips: the bar keys them by their test ids (a
          // key spread into JSX warns in React 19).
          chips={[
            ...MEMORY_KINDS.map((kind) => ({
              glyph: kindGlyph(kind),
              label: kindLabel(kind),
              count: kindCounts.get(kind) ?? 0,
              pressed: refinement.kinds.includes(kind),
              onToggle: () => toggleKind(kind),
              testId: `memory-records-kind:${kind}`,
            })),
            ...TRUST_STEPS.filter((step) => (trustCounts.get(step.level) ?? 0) > 0 || refinement.trust.includes(step.level)).map(
              (step, index) => ({
                className: cx("memory-refine__trust", index === 0 && "is-first"),
                label: (
                  <span className="memory-chip-label">
                    <TrustLadder level={step.level} label={step.label} className="memory-ladder--bare" />
                    {step.label}
                  </span>
                ),
                ariaLabel: `${step.label} trust, ${plural(trustCounts.get(step.level) ?? 0, "record")}`,
                count: trustCounts.get(step.level) ?? 0,
                pressed: refinement.trust.includes(step.level),
                onToggle: () => toggleTrust(step.level),
                testId: `memory-records-trust:${step.level}`,
              }),
            ),
          ]}
          modified={refined}
          clearTestId="memory-records-refine-clear"
          onClear={() => props.onRefinement({ text: "", kinds: [], trust: [] })}
        />
      </div>

      {view !== "clusters" && range.total > 1 && !pageLoading ? (
        <div className="memory-records__range" data-testid="memory-records-pages">
          <Button size="sm" variant="ghost" onClick={() => {
            const scroller = root.current?.closest(".cc-panel__body");
            if (scroller) scroller.scrollTop = 0;
            root.current?.querySelector<HTMLInputElement>(".memory-refine input")?.focus({ preventScroll: true });
          }}>Find</Button>
          <RangePager range={range} label={refined ? "matching records" : "loaded records"} onChange={changePage} />
        </div>
      ) : null}
      {sortMode === "utility" ? (
        <Notice testId="memory-utility-note">
          {`Least useful first: records given to agents at least ${DEAD_INJECTION_THRESHOLD} times and never judged useful lead, marked Never useful. Space spent is estimated from how often each was given and its size.`}
        </Notice>
      ) : null}
      {!loaded || pageLoading ? <LoadingState label="Loading records" rows={4} /> : null}
      {filterFailed ? (
        <Notice
          tone="warn"
          role="status"
          testId="memory-records-error"
          action={
            <Button size="sm" data-testid="memory-retry-filter" onClick={event => {
              retryFocus.current = event.detail === 0 ? "replace" : null;
              props.onFilterApply(filter);
            }}>Retry</Button>
          }
        >
          Couldn’t load matching records. {listView.records.length > 0 ? "Showing previous results. " : ""}
          {pageProblem.message}
        </Notice>
      ) : null}
      {empty && !pageProblem ? (
        recordsDenied || listView.denied ? (
          <EmptyState
            kind="no-access"
            testId="memory-records-empty"
            title="Records: no access."
            body="Your access does not include reading these memory records."
          />
        ) : filtered || refined ? (
          <EmptyState
            kind="filtered"
            testId="memory-records-empty"
            title={refined ? "No loaded record matches." : "No records match these filters."}
            action={
              <Button
                onClick={() => {
                  if (refined) props.onRefinement({ text: "", kinds: [], trust: [] });
                  if (filtered) props.onFilterApply({});
                }}
              >
                Clear filters
              </Button>
            }
          />
        ) : (
          <EmptyState
            testId="memory-records-empty"
            title="No memory records yet."
            body="Agents and the memory steward add facts, preferences and procedures here as they work."
          />
        )
      ) : null}
      {loaded && !pageLoading && !filterFailed && listView.denied && listView.records.length > 0 ? (
        <Notice tone="locked" testId="memory-records-denied-note">
          Further pages: no access. Loading more of this list was denied for your access.
        </Notice>
      ) : null}

      {loaded && !pageLoading && !empty ? (
        view === "clusters" ? (
          <RecordsClusters
            records={clusterRecords}
            selectedKinds={refinement.kinds}
            onPick={(kind) => {
              props.onRefinement({ ...refinement, kinds: [kind] });
              props.onView("list");
            }}
            onOpenRecord={onSelectRecord}
          />
        ) : view === "timeline" ? (
          <RecordsTimeline
            records={visible}
            now={now}
            openId={openId}
            query={refinement.text}
            onSelectRecord={onSelectRecord}
          />
        ) : refined || listView.mode === "flat" ? (
          <section className="cc-section memory-record-group">
            <SectionHeader
              label={filterFailed ? "Previous results" : sortMode === "utility" && !filtered && !refined ? "Least useful first" : "Matching records"}
              count={flatRecords.length}
            />
            <RowList>
              {visible.map((record) => (
                <MemoryRecordRow
                  key={record.id}
                  record={record}
                  showScope
                  query={refinement.text}
                  utilityMode={sortMode === "utility"}
                  selected={record.id === openId}
                  onSelect={() => onSelectRecord(realmOfRecord(record), record.id)}
                />
              ))}
            </RowList>
          </section>
        ) : (
          groups.map((group) => (
            <section className="cc-section memory-record-group" key={group.key} data-testid={`memory-group:${group.key}`}>
              <SectionHeader
                className="memory-record-group__head"
                label={
                  <>
                    {group.scope.scope === "identity" ? (
                      <AgentName id={group.scope.identity} link />
                    ) : group.scope.scope === "mob" ? (
                      <span title={group.scope.mob}>{scopeHeading(group.scope, nameOf)}</span>
                    ) : (
                      scopeHeading(group.scope, nameOf)
                    )}
                    {multiRealm ? (
                      <span title={`Realm ${group.scope.realm}`}>{` · ${realmSpaceName(group.scope.realm)}`}</span>
                    ) : null}
                  </>
                }
                count={group.records.length}
              />
              <RowList>
                {group.records.map((record) => (
                  <MemoryRecordRow
                    key={record.id}
                    record={record}
                    selected={record.id === openId}
                    onSelect={() => onSelectRecord(realmOfRecord(record), record.id)}
                  />
                ))}
              </RowList>
            </section>
          ))
        )
      ) : null}

      {view !== "clusters" && range.end < range.count ? (
        <div className="memory-load-more">
          <Button onClick={event => {
            focusNext.current = event.detail === 0;
            changePage(range.index + 1);
          }}>
            {`Next ${plural(Math.min(range.count - range.end, pageSize), "record")}`}
          </Button>
          <span className="memory-load-more__note">{`${range.end} of ${range.count.toLocaleString()}`}</span>
        </div>
      ) : null}
      {appendFailed ? (
        <Notice tone="warn" role="status" testId="memory-records-error">
          Couldn’t load more records. {pageProblem.message}
        </Notice>
      ) : null}
      {listView.cursor && canQuery && !recordsDenied && !filterFailed && !(refined && !filtered && readComplete)
        && (refined || view === "clusters" || range.end === range.count) ? (
        <div className="memory-load-more" aria-busy={appending}>
          <Button data-testid="memory-load-more" disabled={pageLoading || appending} onClick={loadMore}>
            {appending ? "Loading records…" : appendFailed ? "Retry loading more" : refined ? "Search more records" : "Load more records"}
          </Button>
          <span className="memory-load-more__note">
            {refined
              ? `Searching ${plural(corpus.length, "loaded record")}.`
              : `${plural(listView.records.length, "record")} loaded.`}
          </span>
        </div>
      ) : null}
    </div>
  );
}

