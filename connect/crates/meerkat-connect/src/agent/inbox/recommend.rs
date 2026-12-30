//! Session-local storage and operator annotations for registry recommendations.
use super::{Inbox, Listing, PackageListing, ProposalError, Suggestion};
use async_trait::async_trait;
pub(crate) use meerkat_connect::provisioning::is_registry_recommendation_tool as reserved;
use meerkat_connect::provisioning::research::registry::{
    NpmListing, RegistryRecommendation, RegistryRecommendationSink,
};
#[cfg(test)]
pub(crate) use meerkat_connect::provisioning::{
    RECOMMEND_REGISTRY_NPM as NPM, RECOMMEND_REGISTRY_PACKAGE as PACKAGE,
    RECOMMEND_REGISTRY_SERVER as NAME,
};
use meerkat_core::{RunId, SessionId};

#[async_trait]
impl RegistryRecommendationSink for Inbox {
    async fn submit_recommendation(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        recommendation: RegistryRecommendation,
    ) -> Result<(), ProposalError> {
        self.record(
            session,
            run,
            call_id,
            Suggestion::Recommendation(recommendation),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PackageReview {
    pub item: PackageListing,
    pub conflict: bool,
    pub notes: Vec<String>,
}

impl Inbox {
    pub(crate) fn npm_review(&self) -> super::super::Result<Vec<(NpmListing, Vec<String>)>> {
        let Some(registry) = &self.registry else {
            return Ok(Vec::new());
        };
        self.annotate_npm(registry.npm_packages()?)
    }

    fn annotate_npm(
        &self,
        listings: Vec<NpmListing>,
    ) -> super::super::Result<Vec<(NpmListing, Vec<String>)>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(listings
            .iter()
            .filter(|item| !item.conflicts_with(&listings))
            .map(|item| {
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Recommendation(RegistryRecommendation::Npm {
                            listing,
                            need,
                            rationale,
                        }) if listing == item => {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                (item.clone(), notes)
            })
            .collect())
    }

    pub(crate) fn package_review(
        &self,
        packages: &[PackageListing],
    ) -> super::super::Result<Vec<PackageReview>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(packages
            .iter()
            .map(|item| {
                // A later search can reveal conflicting evidence. Preserve the
                // original receipt without endorsing either digest in that case.
                let conflict = item.conflicts_with(packages);
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Recommendation(RegistryRecommendation::Package {
                            listing: package,
                            need,
                            rationale,
                        }) if !conflict && package == item => {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                PackageReview {
                    item: item.clone(),
                    conflict,
                    notes,
                }
            })
            .collect())
    }

    pub(crate) fn registry_review(&self) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        self.annotate(self.listings()?)
    }

    fn annotate(
        &self,
        listings: Vec<Listing>,
    ) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(listings
            .into_iter()
            .map(|listing| {
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Recommendation(RegistryRecommendation::Server {
                            listing: item,
                            need,
                            rationale,
                        }) if *item == listing => {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                (listing, notes)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::provisioning::ContentDigest;

    #[tokio::test]
    async fn npm_recommendations_bind_both_registry_and_npm_versions() {
        let item = NpmListing {
            name: "org.example/maps".into(),
            version: "1".into(),
            package: "@example/maps".into(),
            package_version: "2.1.0".into(),
        };
        let session = SessionId::new();
        let inbox = Inbox::new(session.clone(), None);
        let run = RunId::new();
        let pick = || RegistryRecommendation::Npm {
            listing: item.clone(),
            need: "Maps".into(),
            rationale: "May provide routes".into(),
        };
        for _ in 0..2 {
            inbox
                .submit_recommendation(&session, &run, "pick", pick())
                .await
                .unwrap();
        }
        let rows = inbox
            .annotate_npm(vec![
                item.clone(),
                NpmListing {
                    name: "org.other/maps".into(),
                    ..item.clone()
                },
                NpmListing {
                    version: "2".into(),
                    ..item.clone()
                },
            ])
            .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].1.len(), 1);
        assert!(rows[0].1[0].contains("May provide routes"));
        assert!(rows[1..].iter().all(|(_, notes)| notes.is_empty()));
        for changed in [
            NpmListing {
                package: "maps".into(),
                ..item.clone()
            },
            NpmListing {
                package_version: "2.1.1".into(),
                ..item.clone()
            },
        ] {
            assert!(
                inbox
                    .annotate_npm(vec![item.clone(), changed])
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.npm_review().unwrap().is_empty());
    }

    fn package(name: &str) -> PackageListing {
        PackageListing {
            name: format!("org.example/{name}"),
            version: "1".into(),
            archive_url: format!("https://downloads.example.org/{name}.mcpb"),
            archive_sha256: ContentDigest::of_bytes(name.as_bytes()),
        }
    }

    fn pick(item: &PackageListing) -> RegistryRecommendation {
        RegistryRecommendation::Package {
            listing: item.clone(),
            need: "Train times".into(),
            rationale: "Rail seems relevant. Verify coverage.".into(),
        }
    }

    #[tokio::test]
    async fn package_recommendations_only_annotate_the_exact_observed_release() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let flights = package("flights");
        let rail = package("rail");
        let mut packages = vec![flights.clone(), rail.clone()];
        let choice = || pick(&rail);
        assert!(
            inbox
                .submit_recommendation(&SessionId::new(), &run, "pick", choice())
                .await
                .is_err()
        );
        for _ in 0..2 {
            inbox
                .submit_recommendation(&session, &run, "pick", choice())
                .await
                .unwrap();
        }
        let other = pick(&flights);
        assert_eq!(
            inbox
                .submit_recommendation(&session, &run, "pick", other)
                .await,
            Err(ProposalError::Refused)
        );
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.servers().unwrap().is_empty());
        assert!(
            inbox.annotate(vec![listing("rail")]).unwrap()[0]
                .1
                .is_empty()
        );
        let rows = inbox.package_review(&packages).unwrap();
        assert_eq!(rows[0].item, flights);
        assert!(rows[0].notes.is_empty());
        assert_eq!(rows[1].item, rail);
        assert_eq!(rows[1].notes.len(), 1);
        assert!(rows[1].notes[0].contains("Train times"));
        assert!(rows[1].notes[0].contains("Verify coverage"));

        let replaced = PackageListing {
            archive_sha256: ContentDigest::of_bytes(b"changed"),
            ..rail.clone()
        };
        assert!(
            inbox
                .package_review(std::slice::from_ref(&replaced))
                .unwrap()[0]
                .notes
                .is_empty()
        );
        packages.push(replaced);
        assert!(
            inbox.package_review(&packages).unwrap()[1..]
                .iter()
                .all(|row| row.conflict && row.notes.is_empty())
        );
    }

    fn listing(name: &str) -> Listing {
        Listing {
            name: format!("org.example/{name}"),
            version: "1".into(),
            endpoint: format!("https://example.org/{name}"),
            website: None,
        }
    }

    fn select(item: &Listing) -> RegistryRecommendation {
        RegistryRecommendation::Server {
            listing: item.clone(),
            need: "Train times".into(),
            rationale: "Rail is a closer match than flights. Check coverage.".into(),
        }
    }

    #[tokio::test]
    async fn recommendation_keeps_the_exact_listing_and_original_order() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let flights = listing("flights");
        let rail = listing("rail");
        let choice = || select(&rail);
        assert!(
            inbox
                .submit_recommendation(&SessionId::new(), &run, "pick", choice())
                .await
                .is_err()
        );
        for _ in 0..2 {
            inbox
                .submit_recommendation(&session, &run, "pick", choice())
                .await
                .unwrap();
        }
        let changed = select(&flights);
        assert_eq!(
            inbox
                .submit_recommendation(&session, &run, "pick", changed)
                .await,
            Err(ProposalError::Refused)
        );
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.servers().unwrap().is_empty());
        let mut updated = rail.clone();
        updated.version = "2".into();
        let rows = inbox
            .annotate(vec![flights.clone(), rail.clone(), updated.clone()])
            .unwrap();
        assert_eq!(rows[0], (flights, vec![]));
        assert_eq!(rows[1].0, rail);
        assert_eq!(rows[1].1.len(), 1);
        assert!(rows[1].1[0].contains("Train times"));
        assert!(rows[1].1[0].contains("closer match than flights"));
        assert_eq!(rows[2], (updated, vec![]));
    }
}
