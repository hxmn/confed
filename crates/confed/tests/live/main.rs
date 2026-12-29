//! Tests against a throwaway Confluence Cloud site, as `docs/scenarios/SCENARIO-0001-live-cloud.md` describes.

#[path = "../e2e/binary.rs"]
mod binary;
#[path = "../e2e/failure.rs"]
mod failure;

mod checker;
mod page_files;
mod site;
mod test_space;

mod admin;
mod attachments;
mod comments;
mod connection;
mod converter;
mod labels;
mod leftovers;
mod page_changes;
mod scale;
mod spaces;
