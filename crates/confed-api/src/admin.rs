//! The administration half of the client contract, kept apart so that the sync engine's contract
//! does not carry it. [`ConfluenceClient::admin`] says whether a client has it.

use crate::client::ConfluenceClient;
use crate::error::{ApiError, ApiResult};
use crate::types::{
    Group, NewUser, RoleAssignment, RoleMode, SpaceOperation, SpacePermission, SpaceRole, Subject,
    User, UserUpdate,
};
use async_trait::async_trait;

/// Users, groups and space permissions, for an administrator's credential. A user is named by
/// username on Data Center and by account id on Cloud, a group by name.
///
/// Every method defaults to unsupported, so a client implements only what its flavor has.
///
/// # Errors
///
/// Every method can fail as [`ConfluenceClient`]'s do, and with [`ApiError::Unsupported`] when the
/// flavor has no API for it.
#[async_trait]
pub trait AdminClient: ConfluenceClient {
    /// Creates a user in the server's own directory.
    async fn create_user(&self, user: &NewUser) -> ApiResult<User> {
        let _ = user;
        Err(ApiError::unsupported(self.flavor(), "create a user"))
    }

    /// Changes the profile fields that `update` names.
    async fn update_user(&self, username: &str, update: &UserUpdate) -> ApiResult<()> {
        let _ = (username, update);
        Err(ApiError::unsupported(
            self.flavor(),
            "change a user's profile",
        ))
    }

    /// Disables a user, who keeps their content and can no longer sign in, or enables them again.
    async fn set_user_enabled(&self, username: &str, enabled: bool) -> ApiResult<()> {
        let _ = (username, enabled);
        Err(ApiError::unsupported(
            self.flavor(),
            "disable or enable a user",
        ))
    }

    /// Deletes a user from the server's directory.
    async fn delete_user(&self, username: &str) -> ApiResult<()> {
        let _ = username;
        Err(ApiError::unsupported(self.flavor(), "delete a user"))
    }

    /// The groups a user belongs to.
    async fn user_groups(&self, user: &str) -> ApiResult<Vec<Group>> {
        let _ = user;
        Err(ApiError::unsupported(self.flavor(), "list a user's groups"))
    }

    /// The groups on the site, at most `limit` of them.
    async fn list_groups(&self, limit: Option<usize>) -> ApiResult<Vec<Group>> {
        let _ = limit;
        Err(ApiError::unsupported(self.flavor(), "list groups"))
    }

    /// Creates an empty group.
    async fn create_group(&self, name: &str) -> ApiResult<Group> {
        let _ = name;
        Err(ApiError::unsupported(self.flavor(), "create a group"))
    }

    /// Deletes a group; its members stay.
    async fn delete_group(&self, name: &str) -> ApiResult<()> {
        let _ = name;
        Err(ApiError::unsupported(self.flavor(), "delete a group"))
    }

    /// The people in a group, at most `limit` of them.
    async fn group_members(&self, group: &str, limit: Option<usize>) -> ApiResult<Vec<User>> {
        let _ = (group, limit);
        Err(ApiError::unsupported(
            self.flavor(),
            "list a group's members",
        ))
    }

    /// Puts a user in a group.
    async fn add_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        let _ = (group, user);
        Err(ApiError::unsupported(
            self.flavor(),
            "add a user to a group",
        ))
    }

    /// Takes a user out of a group.
    async fn remove_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        let _ = (group, user);
        Err(ApiError::unsupported(
            self.flavor(),
            "remove a user from a group",
        ))
    }

    /// Whether the site grants space access as permissions, as roles, or both.
    async fn space_role_mode(&self) -> ApiResult<RoleMode> {
        Ok(RoleMode::Permissions)
    }

    /// Every permission granted in a space.
    async fn space_permissions(&self, space_key: &str) -> ApiResult<Vec<SpacePermission>> {
        let _ = space_key;
        Err(ApiError::unsupported(
            self.flavor(),
            "list space permissions",
        ))
    }

    /// Grants `operations` in a space and leaves the subject's others alone.
    async fn grant_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        let _ = (space_key, subject, operations);
        Err(ApiError::unsupported(
            self.flavor(),
            "grant space permissions",
        ))
    }

    /// Revokes `operations` in a space and leaves the subject's others alone.
    async fn revoke_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        let _ = (space_key, subject, operations);
        Err(ApiError::unsupported(
            self.flavor(),
            "revoke space permissions",
        ))
    }

    /// The roles a space can assign.
    async fn space_roles(&self, space_key: &str) -> ApiResult<Vec<SpaceRole>> {
        let _ = space_key;
        Err(ApiError::unsupported(self.flavor(), "list space roles"))
    }

    /// Who holds which role in a space.
    async fn space_role_assignments(&self, space_key: &str) -> ApiResult<Vec<RoleAssignment>> {
        let _ = space_key;
        Err(ApiError::unsupported(
            self.flavor(),
            "list space role assignments",
        ))
    }

    /// Assigns `role_id` to the subject in a space, or takes the subject's role away with `None`.
    async fn set_space_role(
        &self,
        space_key: &str,
        subject: &Subject,
        role_id: Option<&str>,
    ) -> ApiResult<()> {
        let _ = (space_key, subject, role_id);
        Err(ApiError::unsupported(self.flavor(), "assign a space role"))
    }
}
