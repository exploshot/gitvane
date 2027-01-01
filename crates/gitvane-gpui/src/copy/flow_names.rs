use texts::Text;
use workspace_runtime::flows::{
    BUILTIN_FLOW_NAME, BUILTIN_STEP_NAMES, RELEASE_FLOW_NAME, RELEASE_STEP_NAMES, is_included,
};

pub fn flow_name(id: &str, name: &str) -> String {
    let built_in = is_included(id) && [BUILTIN_FLOW_NAME, RELEASE_FLOW_NAME].contains(&name);
    let names = [super::FLOW_BUILTIN_DELIVERY, super::COMMON_RELEASE];
    drawn(built_in, &names, name)
}

pub fn step_name(id: &str, label: &str) -> String {
    let built_in =
        BUILTIN_STEP_NAMES.iter().chain(&RELEASE_STEP_NAMES).any(|step| *step == (id, label));
    let names = [
        super::COMMON_TASK_RECEIVED,
        super::COMMON_PLAN_THE_TASKS,
        super::COMMON_DO_THE_WORK,
        super::COMMON_REVIEW,
        super::COMMON_TRY_AGAIN,
        super::COMMON_ASK_A_PERSON,
        super::COMMON_COLLECT_THE_WORK,
        super::COMMON_TEST_AND_MERGE,
        super::COMMON_TIDY_UP,
        super::COMMON_UPDATE_FROM_THE_SERVER,
        super::COMMON_MOVE_BRANCH_FORWARD,
        super::COMMON_CREATE_TAG,
        super::COMMON_UPLOAD,
    ];
    drawn(built_in, &names, label)
}

fn drawn(built_in: bool, names: &[Text], stored: &str) -> String {
    names
        .iter()
        .find(|name| built_in && name.english() == stored)
        .map_or_else(|| stored.to_owned(), |name| name.as_str().to_owned())
}
