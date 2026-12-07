//! Privilege declarations retained by schema object definitions.

/// A recorded GRANT or REVOKE operation.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribePrivilegeDeclaration {
    operation: DescribePrivilegeOperation,
    privileges: Vec<DescribeDeclaredPrivilege>,
    grantees: Vec<DescribePrivilegeRole>,
    grantor: Option<DescribePrivilegeRole>,
}

impl DescribePrivilegeDeclaration {
    /// Construct a privilege declaration in catalog order.
    pub fn new(
        operation: DescribePrivilegeOperation,
        privileges: Vec<DescribeDeclaredPrivilege>,
        grantees: Vec<DescribePrivilegeRole>,
        grantor: Option<DescribePrivilegeRole>,
    ) -> Self {
        Self {
            operation,
            privileges,
            grantees,
            grantor,
        }
    }

    /// Read the operation.
    pub const fn operation(&self) -> &DescribePrivilegeOperation {
        &self.operation
    }

    /// Read the privileges.
    pub fn privileges(&self) -> &[DescribeDeclaredPrivilege] {
        &self.privileges
    }

    /// Read the grantees.
    pub fn grantees(&self) -> &[DescribePrivilegeRole] {
        &self.grantees
    }

    /// Read the explicit grantor.
    pub const fn grantor(&self) -> Option<&DescribePrivilegeRole> {
        self.grantor.as_ref()
    }
}

/// A privilege and its explicitly listed columns.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeDeclaredPrivilege {
    name: String,
    columns: Vec<String>,
}

impl DescribeDeclaredPrivilege {
    /// Construct a privilege and its column scope.
    pub fn new(name: String, columns: Vec<String>) -> Self {
        Self { name, columns }
    }

    /// Read the privilege name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Read the explicit column scope.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }
}

/// Retained GRANT or REVOKE options.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", content = "options", rename_all = "snake_case")]
pub enum DescribePrivilegeOperation {
    /// GRANT and whether it includes the grant option.
    Grant(bool),
    /// REVOKE options.
    Revoke(DescribeRevokeOptions),
}

/// Retained options for REVOKE.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeRevokeOptions {
    grant_option_only: bool,
    cascade: bool,
}

impl DescribeRevokeOptions {
    /// Construct the retained options.
    pub const fn new(grant_option_only: bool, cascade: bool) -> Self {
        Self {
            grant_option_only,
            cascade,
        }
    }

    /// Whether the operation revokes the grant option only.
    pub const fn grant_option_only(&self) -> bool {
        self.grant_option_only
    }

    /// Whether the operation uses CASCADE.
    pub const fn cascade(&self) -> bool {
        self.cascade
    }
}

/// Grantee or grantor in a recorded privilege declaration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum DescribePrivilegeRole {
    /// PUBLIC pseudo-role.
    Public,
    /// Explicitly named role.
    Named(String),
    /// Symbolic session role.
    Session(String),
}
