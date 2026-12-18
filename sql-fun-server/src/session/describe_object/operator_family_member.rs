//! Shared projection of operator family slots, independent of ownership.

use crate::session::{
    describe_object::{qualified_name, type_reference},
    resource_id::{named_resource_id, resource_type},
};
use ::sql_fun_server_api::payloads::{
    DescribeOperatorFamilyMember, DescribeOperatorFamilyMemberKind, ListObjectKind,
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, NamedCatalogKind},
    sem::{OperatorFamilyKey, OperatorFamilyMember},
};

pub(super) fn family_id(key: &OperatorFamilyKey) -> String {
    named_resource_id(
        NamedCatalogKind::OperatorFamily(key.method()),
        ListObjectKind::OperatorFamily.resource_token(),
        key.name(),
    )
}

pub(super) fn project_members(
    catalog: &dyn BaseParseContext,
    slots: &mut [OperatorFamilyMember<'_>],
) -> Vec<DescribeOperatorFamilyMember> {
    slots.sort_by_cached_key(|slot| {
        (
            !slot.is_operator(),
            slot.number(),
            resource_type(Some(slot.left()), catalog),
            resource_type(Some(slot.right()), catalog),
        )
    });
    slots
        .iter()
        .filter_map(|slot| project_member(catalog, slot))
        .collect()
}

fn project_member(
    catalog: &dyn BaseParseContext,
    slot: &OperatorFamilyMember<'_>,
) -> Option<DescribeOperatorFamilyMember> {
    let kind = if slot.is_operator() {
        DescribeOperatorFamilyMemberKind::operator()
    } else {
        DescribeOperatorFamilyMemberKind::function()
    };
    Some(DescribeOperatorFamilyMember::new(
        kind,
        slot.number(),
        type_reference(catalog, slot.left(), None),
        type_reference(catalog, slot.right(), None),
        qualified_name(&slot.name()?),
        slot.order_family().map(family_id),
    ))
}
