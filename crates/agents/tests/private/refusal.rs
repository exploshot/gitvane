macro_rules! assert_refused {
    ($result:expr, $stage:ident, $reason:ident) => {
        assert!(matches!(
            $result,
            Err(shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::$stage,
                reason: shared_errors::MicroVmRefusal::$reason,
            })
        ))
    };
}
