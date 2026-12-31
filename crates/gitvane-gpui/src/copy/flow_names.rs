use texts::Text;
use workspace_runtime::flows::{
    BUILTIN_FLOW_NAME, BUILTIN_STEP_NAMES, RELEASE_FLOW_NAME, RELEASE_STEP_NAMES, is_included,
};

pub fn flow_name(id: &str, name: &str) -> String {
    let built_in = is_included(id) && [BUILTIN_FLOW_NAME, RELEASE_FLOW_NAME].contains(&name);
    let names = [super::FLOW_BUILTIN_DELIVERY, super::FLOW_BUILTIN_RELEASE];
    drawn(built_in, &names, name)
}

pub fn step_name(id: &str, label: &str) -> String {
    let built_in =
        BUILTIN_STEP_NAMES.iter().chain(&RELEASE_STEP_NAMES).any(|step| *step == (id, label));
    let names = [
        super::FLOW_BUILTIN_TASK_RECEIVED,
        super::FLOW_BUILTIN_PLAN_TASKS,
        super::FLOW_BUILTIN_DO_WORK,
        super::FLOW_BUILTIN_REVIEW,
        super::FLOW_BUILTIN_TRY_AGAIN,
        super::FLOW_BUILTIN_ASK_PERSON,
        super::FLOW_BUILTIN_COLLECT_WORK,
        super::FLOW_BUILTIN_TEST_MERGE,
        super::FLOW_BUILTIN_TIDY_UP,
        super::FLOW_BUILTIN_UPDATE_SERVER,
        super::FLOW_BUILTIN_MOVE_BRANCH,
        super::FLOW_BUILTIN_CREATE_TAG,
        super::FLOW_BUILTIN_UPLOAD,
    ];
    drawn(built_in, &names, label)
}

fn drawn(built_in: bool, names: &[Text], stored: &str) -> String {
    names
        .iter()
        .find(|name| built_in && name.english() == stored)
        .map_or_else(|| stored.to_owned(), |name| name.as_str().to_owned())
}
