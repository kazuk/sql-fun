//! Projection of retained privilege declarations.

use ::sql_fun_server_api::payloads::{
    DescribeDeclaredPrivilege, DescribePrivilegeDeclaration, DescribePrivilegeOperation,
    DescribePrivilegeRole, DescribeRevokeOptions,
};
use ::sql_fun_sqlast::sem::{
    ObjectPrivilegeDeclaration, OwnerSpecification, PrivilegeOperation, PrivilegeRole,
};

pub(super) fn declaration(value: &ObjectPrivilegeDeclaration) -> DescribePrivilegeDeclaration {
    let operation = match value.operation() {
        PrivilegeOperation::Grant(option) => DescribePrivilegeOperation::Grant(*option),
        PrivilegeOperation::Revoke(option, cascade) => {
            DescribePrivilegeOperation::Revoke(DescribeRevokeOptions::new(*option, *cascade))
        }
    };
    DescribePrivilegeDeclaration::new(
        operation,
        value
            .privileges()
            .iter()
            .map(|privilege| {
                DescribeDeclaredPrivilege::new(
                    privilege.name().to_owned(),
                    privilege.columns().to_vec(),
                )
            })
            .collect(),
        value.grantees().iter().filter_map(role).collect(),
        if let Some(grantor) = value.grantor() {
            role(grantor)
        } else {
            None
        },
    )
}

fn role(value: &PrivilegeRole) -> Option<DescribePrivilegeRole> {
    match value {
        PrivilegeRole::Public => Some(DescribePrivilegeRole::Public),
        PrivilegeRole::Role(value) => owner(value),
    }
}
pub(super) fn owner(owner: &OwnerSpecification) -> Option<DescribePrivilegeRole> {
    if let Some(name) = owner.name() {
        Some(DescribePrivilegeRole::Named(name.to_owned()))
    } else {
        owner
            .session_keyword()
            .map(|keyword| DescribePrivilegeRole::Session(keyword.to_owned()))
    }
}
