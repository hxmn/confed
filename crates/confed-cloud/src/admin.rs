use crate::{encode, v2, CloudClient};
use confed_api::client::ConfluenceClient;
use confed_api::error::{ApiError, ApiResult};
use confed_api::paginate::{collect_cursor, collect_offset};
use confed_api::types::{
    Flavor, Group, Principal, PrincipalKind, RoleAssignment, RoleMode, SpaceId, SpaceOperation,
    SpacePermission, SpaceRole, Subject, User, UserReference,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

// the most the server takes (SPEC-0002#s24)
const GROUP_PAGE_SIZE: usize = 200;

pub(crate) fn organization_only(flavor: Flavor, operation: &str) -> ApiError {
    ApiError::unsupported(flavor, organization_only_operation(operation))
}

/// Names a user-management `operation` together with why a Confluence credential cannot
/// do it on Cloud: accounts belong to the Atlassian organization.
///
/// Use it as the operation of an [`ApiError::Unsupported`]: the text reads on into "is not
/// available on Confluence cloud".
#[must_use]
pub fn organization_only_operation(operation: &str) -> String {
    format!(
        "{operation} (Atlassian accounts belong to the organization: they are managed in \
         admin.atlassian.com or through the Organization API)"
    )
}

#[derive(Debug, Deserialize)]
struct GroupDto {
    name: String,
    #[serde(default)]
    id: Option<String>,
}

impl GroupDto {
    fn into_domain(self) -> Group {
        Group {
            name: self.name,
            id: self.id,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct PrincipalDto {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationDto {
    key: String,
    target_type: String,
}

#[derive(Debug, Deserialize)]
struct PermissionDto {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    principal: PrincipalDto,
    operation: OperationDto,
}

#[derive(Debug, Deserialize)]
struct RoleModeDto {
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RoleDto {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignmentPrincipalDto {
    #[serde(default)]
    principal_type: Option<String>,
    #[serde(default)]
    principal_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignmentDto {
    #[serde(default)]
    principal: AssignmentPrincipalDto,
    #[serde(default)]
    role_id: Option<String>,
}

/// The operation to name in an [`ApiError::Unsupported`] when a space role is asked for
/// anonymous users, who can only be granted permissions on Cloud.
pub const ANONYMOUS_ROLE: &str =
    "assign a space role to anonymous users (grant them permissions instead)";

// a user with a reserved id, in permissions (SPEC-0002#s23)
const ANONYMOUS_ID: &str = "anonymous";

fn kind_of(raw: Option<&str>, id: Option<&str>) -> PrincipalKind {
    if id == Some(ANONYMOUS_ID) {
        return PrincipalKind::Anonymous;
    }
    match raw.map(str::to_ascii_lowercase).as_deref() {
        Some("user") => PrincipalKind::User,
        Some("group") => PrincipalKind::Group,
        Some("anonymous") => PrincipalKind::Anonymous,
        _ => PrincipalKind::Other,
    }
}

struct PrincipalNames {
    groups: HashMap<String, String>,
    users: HashMap<String, Option<String>>,
}

impl CloudClient {
    async fn find_group_id(&self, name: &str) -> ApiResult<String> {
        let found: Vec<GroupDto> = collect_offset(
            &self.http,
            "rest/api/group/picker",
            &[("query", name.to_string())],
            GROUP_PAGE_SIZE,
            None,
        )
        .await?;
        found
            .into_iter()
            .find(|g| g.name == name)
            .and_then(|g| g.id)
            .ok_or_else(|| ApiError::NotFound(format!("group {name}")))
    }

    async fn load_names(&self) -> ApiResult<PrincipalNames> {
        let groups = self
            .admin_list_groups(None)
            .await?
            .into_iter()
            .filter_map(|g| Some((g.id?, g.name)))
            .collect();
        Ok(PrincipalNames {
            groups,
            users: HashMap::new(),
        })
    }

    async fn resolve_principal(
        &self,
        names: &mut PrincipalNames,
        kind: PrincipalKind,
        id: Option<String>,
    ) -> Principal {
        let name = match (kind, &id) {
            (PrincipalKind::Group, Some(id)) => names.groups.get(id).cloned(),
            (PrincipalKind::User, Some(id)) => {
                if let Some(known) = names.users.get(id) {
                    known.clone()
                } else {
                    let found = self
                        .lookup_user(&UserReference::AccountId(id.clone()))
                        .await
                        .ok()
                        .map(|u| u.display_name);
                    names.users.insert(id.clone(), found.clone());
                    found
                }
            }
            _ => None,
        };
        match kind {
            PrincipalKind::Anonymous => Principal::anonymous(),
            _ => Principal {
                kind,
                id,
                name,
                username: None,
            },
        }
    }

    async fn resolve_subject(&self, subject: &Subject) -> ApiResult<(&'static str, String)> {
        Ok(match subject {
            Subject::User(account) => ("user", account.clone()),
            Subject::Group(name) => ("group", self.find_group_id(name).await?),
            Subject::Anonymous => ("user", ANONYMOUS_ID.to_string()),
        })
    }

    async fn find_id_by_key(&self, space_key: &str) -> ApiResult<String> {
        self.find_space_id(&SpaceId::from_key(space_key)).await
    }

    pub(crate) async fn fetch_user_groups(&self, account_id: &str) -> ApiResult<Vec<Group>> {
        let raw: Vec<GroupDto> = collect_offset(
            &self.http,
            "rest/api/user/memberof",
            &[("accountId", account_id.to_string())],
            GROUP_PAGE_SIZE,
            None,
        )
        .await?;
        Ok(raw.into_iter().map(GroupDto::into_domain).collect())
    }

    pub(crate) async fn admin_list_groups(&self, limit: Option<usize>) -> ApiResult<Vec<Group>> {
        let raw: Vec<GroupDto> =
            collect_offset(&self.http, "rest/api/group", &[], GROUP_PAGE_SIZE, limit).await?;
        Ok(raw.into_iter().map(GroupDto::into_domain).collect())
    }

    pub(crate) async fn admin_create_group(&self, name: &str) -> ApiResult<Group> {
        let created: GroupDto = self
            .http
            .post_json("rest/api/group", &json!({ "name": name }))
            .await?;
        Ok(created.into_domain())
    }

    pub(crate) async fn admin_delete_group(&self, name: &str) -> ApiResult<()> {
        let id = self.find_group_id(name).await?;
        self.http
            .delete(&format!("rest/api/group/by-id?id={}", encode(&id)))
            .await
    }

    pub(crate) async fn fetch_group_members(
        &self,
        group: &str,
        limit: Option<usize>,
    ) -> ApiResult<Vec<User>> {
        let id = self.find_group_id(group).await?;
        let raw: Vec<v2::CurrentUser> = collect_offset(
            &self.http,
            &format!("rest/api/group/{}/membersByGroupId", encode(&id)),
            &[],
            GROUP_PAGE_SIZE,
            limit,
        )
        .await?;
        Ok(raw.into_iter().map(v2::CurrentUser::into_domain).collect())
    }

    pub(crate) async fn admin_set_membership(
        &self,
        group: &str,
        account_id: &str,
        add: bool,
    ) -> ApiResult<()> {
        let id = encode(&self.find_group_id(group).await?);
        if add {
            let _: serde_json::Value = self
                .http
                .post_json(
                    &format!("rest/api/group/userByGroupId?groupId={id}"),
                    &json!({ "accountId": account_id }),
                )
                .await?;
            Ok(())
        } else {
            self.http
                .delete(&format!(
                    "rest/api/group/userByGroupId?groupId={id}&accountId={}",
                    encode(account_id)
                ))
                .await
        }
    }

    pub(crate) async fn fetch_role_mode(&self) -> ApiResult<RoleMode> {
        match self
            .http
            .get_json::<RoleModeDto>("api/v2/space-role-mode", &[])
            .await
        {
            Ok(answer) => Ok(match answer.mode.as_deref() {
                Some("ROLES") => RoleMode::Roles,
                Some("ROLES_TRANSITION") => RoleMode::Transition,
                _ => RoleMode::Permissions,
            }),
            // a site without space roles has no such route (SPEC-0002#s22)
            Err(ApiError::NotFound(_)) => Ok(RoleMode::Permissions),
            Err(e) => Err(e),
        }
    }

    async fn list_permissions(&self, space_key: &str) -> ApiResult<Vec<PermissionDto>> {
        let numeric = self.find_id_by_key(space_key).await?;
        collect_cursor(
            &self.http,
            &format!("api/v2/spaces/{numeric}/permissions"),
            &[("limit", "250".to_string())],
            None,
        )
        .await
    }

    pub(crate) async fn fetch_space_permissions(
        &self,
        space_key: &str,
    ) -> ApiResult<Vec<SpacePermission>> {
        let raw = self.list_permissions(space_key).await?;
        let mut names = self.load_names().await?;
        let mut out = Vec::with_capacity(raw.len());
        for permission in raw {
            let kind = kind_of(
                permission.principal.kind.as_deref(),
                permission.principal.id.as_deref(),
            );
            out.push(SpacePermission {
                id: permission.id,
                principal: self
                    .resolve_principal(&mut names, kind, permission.principal.id)
                    .await,
                operation: SpaceOperation::new(
                    permission.operation.target_type,
                    permission.operation.key,
                ),
            });
        }
        Ok(out)
    }

    // one request per operation, all v1 takes (SPEC-0002#s23)
    pub(crate) async fn admin_grant(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        let (kind, identifier) = self.resolve_subject(subject).await?;
        let path = format!("rest/api/space/{}/permission", encode(space_key));
        for op in operations {
            let body = json!({
                "subject": { "type": kind, "identifier": identifier },
                "operation": { "key": op.key, "target": op.target },
            });
            let _: serde_json::Value = self.http.post_json(&path, &body).await?;
        }
        Ok(())
    }

    // everything is looked up before anything is deleted (ADR-0021#d46)
    pub(crate) async fn admin_revoke(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        let (_, identifier) = self.resolve_subject(subject).await?;
        let raw = self.list_permissions(space_key).await?;
        let mut ids = Vec::new();
        for op in operations {
            let found = raw.iter().find(|p| {
                p.principal.id.as_deref() == Some(identifier.as_str())
                    && p.operation.key == op.key
                    && p.operation.target_type == op.target
            });
            match found.and_then(|p| p.id.clone()) {
                Some(id) => ids.push(id),
                None => {
                    return Err(ApiError::NotFound(format!(
                        "{subject} has no {op} permission in space {space_key}"
                    )))
                }
            }
        }
        for id in ids {
            self.http
                .delete(&format!(
                    "rest/api/space/{}/permission/{}",
                    encode(space_key),
                    encode(&id)
                ))
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn fetch_space_roles(&self, space_key: &str) -> ApiResult<Vec<SpaceRole>> {
        let numeric = self.find_id_by_key(space_key).await?;
        let raw: Vec<RoleDto> = collect_cursor(
            &self.http,
            "api/v2/space-roles",
            &[("space-id", numeric), ("limit", "250".to_string())],
            None,
        )
        .await?;
        Ok(raw
            .into_iter()
            .map(|r| SpaceRole {
                name: r.name.unwrap_or_else(|| r.id.clone()),
                id: r.id,
                kind: r.kind.map(|k| k.to_ascii_lowercase()),
                description: r.description,
            })
            .collect())
    }

    pub(crate) async fn fetch_role_assignments(
        &self,
        space_key: &str,
    ) -> ApiResult<Vec<RoleAssignment>> {
        let numeric = self.find_id_by_key(space_key).await?;
        let raw: Vec<AssignmentDto> = collect_cursor(
            &self.http,
            &format!("api/v2/spaces/{numeric}/role-assignments"),
            &[("limit", "250".to_string())],
            None,
        )
        .await?;
        let mut names = self.load_names().await?;
        let mut out = Vec::with_capacity(raw.len());
        for assignment in raw {
            let Some(role_id) = assignment.role_id else {
                continue;
            };
            let kind = kind_of(
                assignment.principal.principal_type.as_deref(),
                assignment.principal.principal_id.as_deref(),
            );
            let principal = self
                .resolve_principal(&mut names, kind, assignment.principal.principal_id)
                .await;
            out.push(RoleAssignment { principal, role_id });
        }
        Ok(out)
    }

    // an array, where an entry without `roleId` takes the role away (SPEC-0002#s22)
    pub(crate) async fn admin_set_role(
        &self,
        space_key: &str,
        subject: &Subject,
        role_id: Option<&str>,
    ) -> ApiResult<()> {
        let (kind, id) = match subject {
            Subject::User(account) => ("USER", account.clone()),
            Subject::Group(name) => ("GROUP", self.find_group_id(name).await?),
            Subject::Anonymous => {
                return Err(ApiError::unsupported(
                    self.flavor(),
                    ANONYMOUS_ROLE.to_string(),
                ))
            }
        };
        let mut entry = json!({ "principal": { "principalType": kind, "principalId": id } });
        if let Some(role) = role_id {
            entry["roleId"] = json!(role);
        }
        let numeric = self.find_id_by_key(space_key).await?;
        let _: serde_json::Value = self
            .http
            .post_json(
                &format!("api/v2/spaces/{numeric}/role-assignments"),
                &json!([entry]),
            )
            .await?;
        Ok(())
    }
}
