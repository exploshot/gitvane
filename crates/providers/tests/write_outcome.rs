use providers::contract::dto::WriteOutcome;

const VALUE: u8 = 7;
const FAULT: &str = "readback failed";
const DETAIL: &str = "submission uncertain";

#[test]
fn into_parts_preserves_all_write_outcome_variants() {
    assert_eq!(WriteOutcome::Confirmed(VALUE).into_parts::<u16>(), Ok((VALUE, None)));
    assert_eq!(
        WriteOutcome::ConfirmedWithFault { value: VALUE, fault: FAULT.to_owned() }
            .into_parts::<u16>(),
        Ok((VALUE, Some(FAULT.to_owned())))
    );
    assert_eq!(
        WriteOutcome::<u8>::Uncertain { detail: DETAIL.to_owned() }.into_parts::<u16>(),
        Err(WriteOutcome::Uncertain { detail: DETAIL.to_owned() })
    );
}
