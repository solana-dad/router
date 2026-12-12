//! **The seam beside the public modules**: the build's module and extras,
//! run by the public service with every public module and the kit's.

mod common;

#[test]
fn every_hold_of_the_seam_beside_the_public_modules() {
    common::holds(true);
}

#[test]
fn the_module_is_refused_at_a_public_modules_number() {
    common::refused_at_a_taken_number(true);
}

#[test]
fn a_route_through_the_module_is_built_only_with_its_row() {
    common::served_alone(true, common::Rowless::NoRow);
}

#[test]
fn a_row_of_another_number_is_not_the_modules() {
    common::served_alone(true, common::Rowless::OtherNumber);
}
