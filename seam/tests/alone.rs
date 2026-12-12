//! **The seam with no public module at all**: the build's module and
//! extras, run by the public service with the kit's venues alone. A
//! public crate that matched on a public venue would fail here.

mod common;

#[test]
fn every_hold_of_the_seam_with_no_public_module() {
    common::holds(false);
}

#[test]
fn the_module_is_refused_at_a_number_the_kit_has() {
    common::refused_at_a_taken_number(false);
}

#[test]
fn a_route_through_the_module_is_built_only_with_its_row() {
    common::served_alone(false, common::Rowless::NoRow);
}

#[test]
fn a_row_of_another_number_is_not_the_modules() {
    common::served_alone(false, common::Rowless::OtherNumber);
}

#[test]
fn two_routers_of_the_build_in_one_process_keep_their_own_taps() {
    common::two_routers_at_once();
}
