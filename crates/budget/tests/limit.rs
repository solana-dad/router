//! The limit's variable: unset is no limit, a limit is read to the byte,
//! and anything else stops the start with the variable named.

use dad_budget::{BudgetError, Limit, LimitWhy, GIB, VARIABLE};

#[test]
fn a_limit_is_a_decimal_number_of_gib_read_to_the_byte() {
    for (value, bytes) in [
        ("1", GIB),
        ("8", 8 * GIB),
        ("4.5", 4 * GIB + GIB / 2),
        ("1.0", GIB),
        ("0001", GIB),
        ("1.25", GIB + GIB / 4),
        // A third of a GiB, rounded down to the byte.
        ("1.333333333333333333", GIB + GIB / 3),
        ("17179869183", 17_179_869_183 * GIB),
    ] {
        assert_eq!(
            Limit::parse(VARIABLE, value).map(Limit::bytes),
            Ok(bytes),
            "{value:?}"
        );
    }
}

#[test]
fn a_value_that_is_no_limit_names_the_variable_and_never_reads_as_a_default() {
    for (value, why) in [
        ("", LimitWhy::NotANumber),
        (" 8", LimitWhy::NotANumber),
        ("8 ", LimitWhy::NotANumber),
        ("8GB", LimitWhy::NotANumber),
        ("8 GiB", LimitWhy::NotANumber),
        ("-1", LimitWhy::NotANumber),
        ("+1", LimitWhy::NotANumber),
        ("1e3", LimitWhy::NotANumber),
        ("8,5", LimitWhy::NotANumber),
        ("8.", LimitWhy::NotANumber),
        (".5", LimitWhy::NotANumber),
        ("1.2.3", LimitWhy::NotANumber),
        ("inf", LimitWhy::NotANumber),
        ("NaN", LimitWhy::NotANumber),
        ("eight", LimitWhy::NotANumber),
        ("0", LimitWhy::Zero),
        ("00", LimitWhy::Zero),
        ("0.0", LimitWhy::Zero),
        ("0.5", LimitWhy::UnderOne),
        ("0.999999999999999999", LimitWhy::UnderOne),
        // Under a byte, and past the digits read: not 0, under 1.
        ("0.0000000001", LimitWhy::UnderOne),
        ("0.0000000000000000001", LimitWhy::UnderOne),
        ("0.0000000000000000000", LimitWhy::Zero),
        ("17179869184", LimitWhy::TooLarge),
        ("99999999999999999999999999999", LimitWhy::TooLarge),
    ] {
        let error = Limit::parse(VARIABLE, value).expect_err(value);
        assert_eq!(
            error,
            BudgetError::Limit {
                name: VARIABLE.to_string(),
                value: value.to_string(),
                why
            },
            "{value:?}"
        );
        let said = error.to_string();
        assert!(
            said.starts_with(&format!("{VARIABLE} = {value:?} ")),
            "{said}"
        );
        assert!(said.contains(why.words()), "{said}");
    }
    // A setting is named the same way.
    let said = Limit::parse("memory.max_gb", "0.5")
        .expect_err("under 1")
        .to_string();
    assert!(
        said.starts_with("memory.max_gb = \"0.5\" is under 1 GiB"),
        "{said}"
    );
}

#[test]
fn the_variable_unset_is_no_limit_and_set_wrong_is_an_error_that_names_it() {
    assert_eq!(
        Limit::from_env("DAD_BUDGET_A_VARIABLE_NOBODY_SETS"),
        Ok(None)
    );
    // Cargo sets this one for every test it runs: a path, and no limit.
    let error = Limit::from_env("CARGO_MANIFEST_DIR").expect_err("a path is no limit");
    assert!(
        matches!(&error, BudgetError::Limit { name, why: LimitWhy::NotANumber, .. } if name == "CARGO_MANIFEST_DIR"),
        "{error:?}"
    );
    assert!(
        error.to_string().starts_with("CARGO_MANIFEST_DIR = "),
        "{error}"
    );
}

/// The budgets at 4, 6 and 8 GiB: `(L − 5 %) / 1.38`, to the hundredth.
#[test]
fn the_budget_is_the_limit_less_five_percent_over_one_point_three_eight() {
    for (gib, hundredths) in [(4, 275), (6, 413), (8, 551)] {
        let budget = Limit::parse(VARIABLE, &gib.to_string())
            .expect("a limit")
            .budget();
        assert_eq!((budget * 100 + GIB / 2) / GIB, hundredths, "{gib} GiB");
    }
    let one = Limit::from_bytes(GIB).expect("1 GiB");
    assert_eq!(one.budget(), GIB * 95 / 138);
    assert_eq!(Limit::from_bytes(GIB - 1), None);
}
