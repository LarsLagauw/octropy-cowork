use crate::email::ReadEmailParts;

use super::*;

#[test]
fn it_should_parse() {
    let valid_emails = [
        "cowork|sean@cowork.local",
        "cowork|sean+testing.thing@example.gc.ca",
        "cowork|###hello###+weird@something-strange.world.tour",
    ];
    let res: Result<Vec<_>, _> = valid_emails
        .iter()
        .copied()
        .map(CoworkUserId::parse_from_str)
        .collect();
    res.unwrap();
}

#[test]
fn it_should_fail() {
    let invalid_emails = [
        "cowork|sean@cowork.local ",
        "cowork| sean@cowork.local",
        "cowork|sean@cowork.local\n",
        "cowork|\nsean@cowork.local",
        "cowork|sean..aye@cowork.local",
        "cowork|sean@@cowork.local",
        "schmacro|sean@cowork.local",
    ];
    invalid_emails
        .iter()
        .copied()
        .map(CoworkUserId::parse_from_str)
        .for_each(|res| {
            res.unwrap_err();
        });
}

#[test]
fn email_works() {
    let id = CoworkUserId::parse_from_str("cowork|###hello###+weird@something-strange.world.tour")
        .unwrap();

    dbg!(&id);

    assert_eq!(
        id.email_part().email_str(),
        "###hello###+weird@something-strange.world.tour"
    );
}

#[test]
fn domain_part_works() {
    let id = CoworkUserId::parse_from_str("cowork|###hello###+weird@something-strange.world.tour")
        .unwrap();

    dbg!(&id);

    assert_eq!(
        id.email_part().domain_part(),
        "something-strange.world.tour"
    );
}

#[test]
fn local_part_works() {
    let id = CoworkUserId::parse_from_str("cowork|###hello###+weird@something-strange.world.tour")
        .unwrap();

    dbg!(&id);

    assert_eq!(id.email_part().local_part(), "###hello###+weird");
}

#[test]
fn casing_matters_for_prefix() {
    let _id = CoworkUserId::parse_from_str("macRo|###hello###+weird@something-strange.world.tour")
        .unwrap_err();
}

#[test]
fn incomplete_input_does_not_panic() {
    assert!(CoworkUserId::parse_from_str("").is_err());
    assert!(CoworkUserId::parse_from_str("cowork").is_err());
    assert!(CoworkUserId::parse_from_str("cowork|").is_err());
}

#[test]
fn casing_ignored_for_email() {
    let id = CoworkUserId::parse_from_str("cowork|###hello###+WEIRD@something-strange.world.tour")
        .unwrap();

    assert_eq!(id.email_part().local_part(), "###hello###+WEIRD");
}

#[test]
fn debug_output_is_simple_string() {
    let id = CoworkUserId::parse_from_str("cowork|hutch@cowork.local").unwrap();
    assert_eq!(format!("{:?}", id), "cowork|hutch@cowork.local");

    let id_str = CoworkUserIdStr::parse_from_str("cowork|hutch@cowork.local").unwrap();
    assert_eq!(format!("{:?}", id_str), "cowork|hutch@cowork.local");
}

#[test]
fn cowork_com_users_are_staff() {
    let id = CoworkUserIdStr::parse_from_str("cowork|teo@cowork.local").unwrap();
    assert!(id.is_cowork_staff());
}

#[test]
fn cowork_com_plus_aliases_are_staff() {
    let id = CoworkUserIdStr::parse_from_str("cowork|teo+notify@cowork.local").unwrap();
    assert!(id.is_cowork_staff());
}

#[test]
fn non_cowork_domains_are_not_staff() {
    let id = CoworkUserIdStr::parse_from_str("cowork|teo@example.com").unwrap();
    assert!(!id.is_cowork_staff());
}

#[test]
fn it_should_fail_this() {
    CoworkUserIdStr::parse_from_str("cowork|a'or$1=$1or'x'='x@y.com").unwrap_err();
}
