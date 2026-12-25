use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use workspace_runtime::code_notes::{
    AuthoredCodeNote, CodeNoteDraft, CodeNoteListing, CodeNotes, line_range, shown_text,
};

const LIST_COMMAND: &str = "code-note.list";
const ADD_COMMAND: &str = "code-note.add";
const EDIT_COMMAND: &str = "code-note.edit";
const REMOVE_COMMAND: &str = "code-note.remove";
const ADD_COMPLETE: &str = "Added note";
const EDIT_COMPLETE: &str = "Edited note";
const REMOVE_COMPLETE: &str = "Removed note";
const DOCUMENT_LABEL: &str = "document";
const OLDER_VERSION: &str = "written for an older version";
const NEED_TERMINAL: &str =
    "agents cannot write notes through gv; adding, changing or removing a note needs a terminal";
const AGENT_LABEL: &str = "written by an agent:";
const UNKNOWN_DEVICE: &str = "unknown device";
const PATH_HELP: &str = "Repository-relative file path";
const ID_HELP: &str = "Note identifier";
const TEXT_HELP: &str = "Note text";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CodeNoteCommand {
    #[command(about = "List code notes of the repository, a directory or a file")]
    List {
        #[arg(help = "Repository-relative file or directory", value_parser = crate::parse_text)]
        path: Option<String>,
    },
    #[command(about = "Add a note to a file or to a line range of it")]
    Add {
        #[arg(help = PATH_HELP, value_parser = crate::parse_text)]
        path: String,
        #[arg(help = TEXT_HELP, value_parser = crate::parse_text)]
        text: String,
        #[arg(long, help = "First line the note is about")]
        line: Option<u32>,
        #[arg(long, requires = "line", help = "Last line the note is about")]
        end_line: Option<u32>,
    },
    #[command(about = "Change the text of one of your notes")]
    Edit {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
        #[arg(help = TEXT_HELP, value_parser = crate::parse_text)]
        text: String,
    },
    #[command(about = "Remove one of your notes")]
    Remove {
        #[arg(help = ID_HELP, value_parser = crate::parse_text)]
        id: String,
    },
}

fn place(held: &AuthoredCodeNote) -> String {
    let anchor = &held.note.anchor.anchor;
    match anchor.line_start {
        0 => anchor.file_path.clone(),
        start => format!("{}:{start}-{}", anchor.file_path, anchor.line_end),
    }
}

fn listing_text(listing: &CodeNoteListing) -> String {
    let mut text = format!("{DOCUMENT_LABEL} {}\n", listing.document);
    for entry in &listing.notes {
        let held = &entry.held;
        text.push_str(&format!("{} {} {}\n", held.note.id, place(held), held.device_id));
        if entry.older_version {
            text.push_str(&format!("  ({OLDER_VERSION})\n"));
        }
        if let Some(agent) = &held.note.agent {
            text.push_str(&format!("  ({AGENT_LABEL} {})\n", shown_text(agent)));
        }
        if entry.unknown_device {
            text.push_str(&format!("  ({UNKNOWN_DEVICE})\n"));
        }
        for line in held.note.text.lines() {
            text.push_str(&format!("  {line}\n"));
        }
    }
    text
}

fn changed(command: &'static str, label: &str, held: &AuthoredCodeNote) -> Result<Output, Failure> {
    Output::new(command, held, format!("{label} {} {}\n", held.note.id, place(held)))
}

pub async fn run(command: CodeNoteCommand, target: &Target) -> Result<Output, Failure> {
    if !matches!(command, CodeNoteCommand::List { .. }) {
        super::history::require_terminal(NEED_TERMINAL)?;
    }
    let local = target.local()?;
    local.admission()?;
    let path = local.repository_path()?;
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let notes = CodeNotes::new(&store, path);
    let vault = gitvane_core::team_document_endpoint::local_key_vault();
    match command {
        CodeNoteCommand::List { path } => {
            let listing = notes.list(&vault, path.as_deref())?;
            let text = listing_text(&listing);
            Output::new(LIST_COMMAND, &listing, text)
        }
        CodeNoteCommand::Add { path, text, line, end_line } => {
            let lines = line_range(line, end_line);
            let draft = CodeNoteDraft { path, lines, text, agent: None, checked: None };
            changed(ADD_COMMAND, ADD_COMPLETE, &notes.add(&vault, draft)?)
        }
        CodeNoteCommand::Edit { id, text } => {
            changed(EDIT_COMMAND, EDIT_COMPLETE, &notes.edit(&vault, &id, text)?)
        }
        CodeNoteCommand::Remove { id } => {
            changed(REMOVE_COMMAND, REMOVE_COMPLETE, &notes.remove(&vault, &id)?)
        }
    }
}
