//! End-to-end tests: the built `confed` binary against a mocked Confluence server.

mod binary;
mod docs_space;
mod failure;
mod instance_root;
mod invocation;
mod schema;
mod stateful_server;

mod scenario_0071_connect_a_workspace;
mod scenario_0072_pull_and_status;
mod scenario_0073_diff_and_export;
mod scenario_0074_push_and_page_changes;
mod scenario_0075_attachments;
mod scenario_0076_inline_comments;
mod scenario_0077_comment_sync;
mod scenario_0078_page_history;
mod scenario_0079_rules_page;
mod scenario_0080_agent_contract;
mod scenario_0081_mkdocs_site;
mod scenario_0082_clone_spaces;
mod scenario_0083_command_line_contract;
#[cfg(unix)]
mod scenario_0084_interrupt;
mod scenario_0085_instance_workspaces;
mod scenario_0086_move_pages;
mod scenario_0087_unfinished_moves;
mod scenario_0088_moves_without_rest;
mod scenario_0089_move_several_pages;
mod scenario_0090_instance_answers;
mod scenario_0091_create_spaces;
mod scenario_0092_administer_an_instance;
mod scenario_0093_copy_permissions;
mod scenario_0094_agents_administer;
mod scenario_0095_admin_commands;
