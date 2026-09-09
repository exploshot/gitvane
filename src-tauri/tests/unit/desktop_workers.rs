use super::*;

#[test]
fn owner_requires_initialization_and_duplicate_calls_cannot_replace_it() {
    let slot = OnceLock::new();
    assert!(
        matches!(current_slot(&slot), Err(Error::Validation { reason }) if reason == NOT_INITIALIZED)
    );
    let scope = Arc::new(RepositoryScope::default());
    let owner = initialize_slot(&slot, scope.clone()).unwrap();
    let observed = current_slot(&slot).unwrap();
    assert!(Arc::ptr_eq(&owner, &observed));
    assert!(Arc::ptr_eq(&owner.leases(), &observed.leases()));
    assert!(Arc::ptr_eq(&owner.gate(), &observed.gate()));
    assert!(
        matches!(initialize_slot(&slot, scope), Err(Error::Validation { reason }) if reason == ALREADY_INITIALIZED)
    );
    assert!(Arc::ptr_eq(&current_slot(&slot).unwrap(), &owner));
}

#[test]
fn concurrent_initializers_publish_exactly_one_owner() {
    let slot = Arc::new(OnceLock::new());
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let scope = Arc::new(RepositoryScope::default());
    let tasks: Vec<_> = (0..2)
        .map(|_| {
            let slot = slot.clone();
            let barrier = barrier.clone();
            let scope = scope.clone();
            std::thread::spawn(move || {
                barrier.wait();
                initialize_slot(&slot, scope)
            })
        })
        .collect();
    let outcomes: Vec<_> = tasks.into_iter().map(|task| task.join().unwrap()).collect();
    assert_eq!(outcomes.len(), 2);
    let mut success = 0;
    let mut refused = 0;
    for outcome in outcomes {
        match outcome {
            Ok(owner) => {
                assert!(Arc::ptr_eq(&owner, &current_slot(&slot).unwrap()));
                success += 1;
            }
            Err(Error::Validation { reason }) => {
                assert_eq!(reason, ALREADY_INITIALIZED);
                refused += 1;
            }
            Err(error) => panic!("unexpected initializer failure: {error}"),
        }
    }
    assert_eq!((success, refused), (1, 1));
}
