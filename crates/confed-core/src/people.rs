//! Naming people: what an author id stands for, as a reader wants to see it.

use crate::workspace::Workspace;
use confed_api::{ConfluenceClient, Flavor, UserReference};
use std::collections::HashMap;

/// The display names of the authors in `ids`, as far as they can be told.
///
/// Cloud identifies an author by account id (`557058:…`), which says nothing
/// to a reader. Each distinct id is looked up once — in the people the
/// workspace already knows, else on the server — and one nobody can name is
/// left out, so the caller shows the id. Data Center authors are already
/// names.
pub async fn author_names(
    client: &dyn ConfluenceClient,
    ws: Option<&Workspace>,
    ids: impl IntoIterator<Item = String>,
) -> HashMap<String, String> {
    let mut names = HashMap::new();
    if client.flavor() != Flavor::Cloud {
        return names;
    }
    for id in ids {
        if id.is_empty() || names.contains_key(&id) {
            continue;
        }
        let known = ws
            .and_then(|ws| ws.state().get_user(&id).ok().flatten())
            .map(|u| u.display_name);
        let name = match known {
            Some(name) => Some(name),
            None => client
                .lookup_user(&UserReference::AccountId(id.clone()))
                .await
                .ok()
                .map(|u| u.display_name),
        };
        if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
            names.insert(id, name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use confed_api::MockClient;

    /// Cloud account ids are named; an id nobody knows is left as it is,
    /// and Data Center names are names already.
    #[tokio::test]
    async fn cloud_authors_are_named() {
        let cloud = MockClient::new(Flavor::Cloud);
        cloud.seed_user("557058:aaaa", "alice", "Alice Ng");
        let names = author_names(
            &cloud,
            None,
            ["557058:aaaa".to_string(), "557058:zzzz".to_string()],
        )
        .await;
        assert_eq!(
            names.get("557058:aaaa").map(String::as_str),
            Some("Alice Ng")
        );
        assert!(!names.contains_key("557058:zzzz"));

        let dc = MockClient::new(Flavor::DataCenter);
        dc.seed_user("alice", "alice", "Alice Ng");
        assert!(
            author_names(&dc, None, ["alice".to_string()])
                .await
                .is_empty(),
            "{:?}",
            author_names(&dc, None, ["alice".to_string()]).await
        );
    }
}
