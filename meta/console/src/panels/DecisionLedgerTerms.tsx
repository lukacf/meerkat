import { KeyValueList, SelectField, formatAbsoluteTime, joinMeta } from "../../../packages/console-components/src/panel-kit";
import type { DecisionLedgerGrant } from "../lib/decision-ledger";

export function durationLabel(value?: DecisionLedgerGrant["duration"]) {
  return value === "once" ? "One-time" : value === "standing" ? "Standing" : undefined;
}

const CLAIM = {
  available: "Available to claim",
  held_by_you: "Claimed by you",
  unavailable: "Unavailable to claim",
};

export function GrantPicker({ grants, selected, onSelect }: {
  grants: readonly DecisionLedgerGrant[];
  selected?: DecisionLedgerGrant;
  onSelect: (grant: DecisionLedgerGrant) => void;
}) {
  return (
    <SelectField label="Authorized work and scope" className="decision-form__picker"
      value={selected ? String(grants.indexOf(selected)) : ""}
      options={[
        { value: "", label: "Choose a grant or enter details below", disabled: true },
        ...grants.map((grant, i) => ({
          value: String(i),
          label: joinMeta(grant.title, grant.work, grant.scope.join(", "), durationLabel(grant.duration),
            grant.responsibility ? "Existing responsibility" : CLAIM[grant.claim]),
        })),
      ]}
      onChange={index => onSelect(grants[Number(index)])}
    />
  );
}

export function GrantTerms({ grant, showClaim }: { grant: DecisionLedgerGrant; showClaim?: boolean }) {
  return (
    <section className="decision-form__terms" aria-label="Host grant">
      <strong>Host grant</strong>
      <KeyValueList items={[
        { label: "Work", value: joinMeta(grant.title, grant.work) },
        showClaim && { label: "Claim", value: CLAIM[grant.claim] },
        { label: "Subject", value: grant.subject },
        { label: "Duration", value: durationLabel(grant.duration) },
        { label: "Review date", value: formatAbsoluteTime(grant.review_at) },
        { label: "Valid until", value: formatAbsoluteTime(grant.expires_at) },
      ]} />
    </section>
  );
}
