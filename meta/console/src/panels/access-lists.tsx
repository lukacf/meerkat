import React from "react";
import {
  AgentAvatar, Button, Chip, EmptyState, KitGlyph, ListRow, RowList, joinMeta, plural,
} from "../../../packages/console-components/src/panel-kit";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import type { ConsoleAccessGroup, ConsoleAccessRule } from "../types";
import type { AccessApprover } from "./access-model";
import { filterWords, useRecordPages } from "./record-pages";

const subjectName = (name: string) => name;
const approverText = ({ id, subjects, groups }: AccessApprover) => [id, ...subjects, ...groups].join(" ");

export function AdminList({ admins }: { admins: string[] }) {
  const { section, filters, visible } = useRecordPages(admins, subjectName, {
    size: 8, label: "admins", testId: "access-admins-search",
  });
  return (
    <div className="record-pages" ref={section}>
      {filters}
      {visible.length ? (
        <RowList>
          {visible.map((admin, index) => (
            <ListRow key={admin + index} dense lead={<AgentAvatar name={admin} />} title={admin} titleAttr={admin} />
          ))}
        </RowList>
      ) : <EmptyState inline title="No matching admins" />}
    </div>
  );
}

export function ApproverList({ approvers }: { approvers: AccessApprover[] }) {
  const { section, filters, visible } = useRecordPages(approvers, approverText, {
    size: 8, label: "approvers", testId: "access-approvers-search",
  });
  return (
    <div className="record-pages" ref={section}>
      {filters}
      {visible.length ? (
        <RowList>
          {visible.map(({ id, subjects, groups }) => (
            <ListRow key={id} dense lead={<KitGlyph name="approvals" />} title={id} titleAttr={id}
              subtitle={joinMeta(
                subjects.length ? subjects.join(", ") : null,
                groups.length ? groups.map(group => group + " group").join(", ") : null,
              )} />
          ))}
        </RowList>
      ) : <EmptyState inline title="No matching approvers" />}
    </div>
  );
}

export const MEMBER_PAGE_SIZE = 12;

function groupTitle(name: string, group: ConsoleAccessGroup) {
  return [name, group.description].join(" ");
}

export function describeGroup([name, group]: [string, ConsoleAccessGroup]) {
  return [groupTitle(name, group), ...(group.members ?? [])].join(" ");
}

export function rulesByGroup(rules: readonly ConsoleAccessRule[]) {
  const groups = new Map<string, ConsoleAccessRule[]>();
  for (const rule of rules) {
    for (const name of new Set(rule.groups)) {
      const used = groups.get(name) ?? [];
      used.push(rule);
      groups.set(name, used);
    }
  }
  return groups;
}

/** One global group search also finds people on the last page of a
 * large group. Keep the matching members in view without changing which
 * members the editor receives. */
function MemberList({ name, group, query, inspect }: {
  name: string;
  group: ConsoleAccessGroup;
  query: string;
  inspect: (subject: string) => void;
}) {
  const [page, setPage] = React.useState(0);
  const all = group.members ?? [];
  const matches = React.useMemo(() => {
    const title = groupTitle(name, group).toLowerCase();
    const words = query.toLowerCase().split(/\s+/).filter(word => !title.includes(word));
    return filterWords(group.members ?? [], words.join(" "), subjectName);
  }, [name, group, query]);
  const range = pageRange(matches.length, MEMBER_PAGE_SIZE, page);
  return (
    <>
      {matches.length < all.length || range.total > 1 ? (
        <div className="access-group__ranges">
          {matches.length < all.length ? <span>{plural(matches.length, "matching member")}</span> : null}
          <RangePager range={range} label={`members of ${name}`} onChange={setPage} />
        </div>
      ) : null}
      <div className="access-group__members">
        {matches.slice(range.start, range.end).map((member, index) => (
          <button key={member + index} type="button" className="access-member"
            aria-label={`Inspect access for ${member}`} title={`Inspect access for ${member}`}
            onClick={() => inspect(member)}>
            <AgentAvatar name={member} />
            <span className="access-member__name">{member}</span>
          </button>
        ))}
      </div>
    </>
  );
}

export function AccessGroupCard({ name, group, rules, titleOf, query, inspect, onEdit, onDelete }: {
  name: string;
  group: ConsoleAccessGroup;
  rules: readonly ConsoleAccessRule[];
  titleOf: (rule: ConsoleAccessRule) => string;
  query: string;
  inspect: (subject: string) => void;
  onEdit?: () => void;
  onDelete?: () => void;
}) {
  const [page, setPage] = React.useState(0);
  const range = pageRange(rules.length, 4, page);
  const count = group.members?.length ?? 0;
  return (
    <section className="access-group" data-testid={`access-group:${name}`}>
      <div className="access-panel__group-head">
        <div className="access-panel__group-text">
          <h3 className="access-panel__group-name" title={name}><NumberedName>{name}</NumberedName></h3>
          <span className="access-panel__group-meta">{plural(count, "member")}</span>
        </div>
        {onEdit || onDelete ? (
          <div className="cc-btn-row">
            {onEdit ? (
              <Button size="sm" data-testid={`access-group-edit:${name}`} onClick={onEdit}>Edit members</Button>
            ) : null}
            {onDelete ? (
              <Button size="sm" variant="danger" data-testid={`access-group-delete:${name}`} onClick={onDelete}>Delete</Button>
            ) : null}
          </div>
        ) : null}
      </div>
      {group.description ? <p className="access-panel__text access-panel__text--inset">{group.description}</p> : null}
      {count ? (
        <MemberList key={query} name={name} group={group} query={query} inspect={inspect} />
      ) : <EmptyState inline title="No members" />}
      <div className="access-group__used" data-testid={`access-group-rules:${name}`}>
        {rules.length ? (
          <>
            <span className="access-group__used-label">Used by</span>
            <RangePager range={range} label={`rules using ${name}`} onChange={setPage} />
            <div className="access-group__rules">
              {rules.slice(range.start, range.end).map(rule => (
                <Chip key={rule.id} mark tone={rule.effect === "deny" ? "crit" : "ok"}
                  variant="quiet" title={titleOf(rule) + " · " + rule.id}>
                  <NumberedName>{titleOf(rule)}</NumberedName>
                </Chip>
              ))}
            </div>
          </>
        ) : "No rule uses this group yet."}
      </div>
    </section>
  );
}
