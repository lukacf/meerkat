//! Project a reviewed team onto Meta's workflow RPCs. All dispatch,
//! ordering, persistence and recovery stay with the native runtime.

use super::{PortableTeam, PortableTeamError};
use meerkat_mob::{FlowRunConfig, MobDefinition, MobRunStatus, RunId};
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Every step receives all activation parameters and each listed step's
/// full output, even across members with different service access.
#[derive(Clone, Serialize)]
pub struct WorkflowStep {
    pub step: String,
    pub member: String,
    pub receives_outputs_from: Vec<String>,
}

/// A fixed selection for one workflow, derived from the approved roster.
/// It conveys no grants and holds no run state.
#[derive(Clone)]
pub struct ReviewedWorkflow {
    project: String,
    name: String,
    digest: String,
    steps: Vec<WorkflowStep>,
    // Meta echoes public identities at admission. Core persists roster IDs.
    public_targets: Value,
    roster_targets: Value,
}

impl PortableTeam {
    /// Bind each role to exactly one durable member before consuming the
    /// team to prepare a host. Compare with the runtime definition on open.
    pub fn workflows(&self) -> Result<BTreeMap<String, ReviewedWorkflow>, PortableTeamError> {
        let mut members = BTreeMap::new();
        for row in &self.roster {
            if members
                .insert(&row.profile, row.identity.as_str())
                .is_some()
            {
                return Err(PortableTeamError::Roster);
            }
        }
        let mut reviewed = BTreeMap::new();
        for (id, flow) in &self.definition.flows {
            let config = FlowRunConfig::from_definition(id.clone(), &self.definition)
                .map_err(|_| PortableTeamError::Definition)?;
            let mut public_targets = json!({});
            let mut roster_targets = json!({});
            let mut steps = Vec::new();
            for (step_id, step) in &flow.steps {
                let role = step.role.as_str();
                let &member = members.get(&step.role).ok_or(PortableTeamError::Roster)?;
                public_targets[role] = json!([member]);
                roster_targets[role] = json!([roster_member_id_for_identity(member)]);
                steps.push(WorkflowStep {
                    step: step_id.as_str().to_owned(),
                    member: member.to_owned(),
                    receives_outputs_from: step
                        .depends_on
                        .iter()
                        .map(|dep| dep.as_str().to_owned())
                        .collect(),
                });
            }
            reviewed.insert(
                id.as_str().to_owned(),
                ReviewedWorkflow {
                    project: self.definition.id.as_str().to_owned(),
                    name: id.as_str().to_owned(),
                    digest: config
                        .definition_digest()
                        .map_err(|_| PortableTeamError::Definition)?,
                    steps,
                    public_targets,
                    roster_targets,
                },
            );
        }
        Ok(reviewed)
    }
}

impl ReviewedWorkflow {
    pub fn steps(&self) -> &[WorkflowStep] {
        &self.steps
    }

    pub fn definition_digest(&self) -> &str {
        &self.digest
    }

    /// Compare Core's canonical run configuration, including the full graph.
    pub fn matches_definition(&self, definition: &MobDefinition) -> bool {
        self.project == definition.id.as_str()
            && FlowRunConfig::from_definition(self.name.as_str().into(), definition)
                .and_then(|config| config.definition_digest())
                .is_ok_and(|digest| digest == self.digest)
    }

    /// Parameters for one explicit `meta/run_flow` call. Activation data
    /// can never supply or replace a role binding.
    pub fn request(&self, params: Map<String, Value>) -> Value {
        json!({"flow_id":self.name,"params":params,"role_targets":self.public_targets})
    }

    /// Decode a JSON object supplied as text. Refuse ambiguous keys,
    /// including nested objects, before creating a run request.
    pub fn request_from_json(&self, input: &str) -> Result<Value, serde_json::Error> {
        serde_json::from_str::<crate::unique_json::UniqueJson>(input)?;
        serde_json::from_str(input).map(|params| self.request(params))
    }

    /// Require Meta's exact public binding echo. A missing or unverifiable
    /// response leaves the outcome uncertain. Do not resubmit automatically.
    pub fn admitted(&self, reply: &Value) -> Option<RunId> {
        if reply["role_targets"] != self.public_targets {
            return None;
        }
        reply["run_id"].as_str()?.parse().ok()
    }

    /// Check a trusted Meta `meta/flow_status` result against the requested
    /// run and approved definition before displaying any of its results.
    pub fn status(&self, id: &RunId, run: &Value) -> Option<MobRunStatus> {
        if run["run_id"] != id.to_string()
            || run["mob_id"] != self.project
            || run["flow_id"] != self.name
            || run["flow_definition_digest"] != self.digest
            || run["role_targets"] != self.roster_targets
        {
            return None;
        }
        serde_json::from_value(run["status"].clone()).ok()
    }
}
