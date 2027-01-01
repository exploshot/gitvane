terminal-new-tab = New tab
terminal-shell-missing = No usable login shell is configured for this account
terminal-directory-unavailable = This folder is no longer available
terminal-pty-failed = Could not open a pseudo terminal
terminal-spawn-failed = Could not start the shell
terminal-ended = The shell in this tab has ended
terminal-ended-at-once = The shell ended at once
terminal-input-queue-full = Too much typed input is still being sent
terminal-search-invalid = That search could not be run
terminal-invalid-grid-size = The terminal panel size is not usable
terminal-text-requires-confirmation = That paste needs confirmation first
terminal-paste-too-large = That paste is too large to preview
terminal-running-program-unknown = A running program (could not be checked)
terminal-shell-failed = The shell stopped unexpectedly
terminal-close-tab-warning = A program is still attached to this tab. Closing it ends that program.
terminal-close-and-discard-warning = Closing ends the programs listed here and discards the unsent text listed here.
terminal-not-running = The shell is not running
terminal-paste-title = Paste multiple lines?
terminal-paste-warning = Review this paste before it reaches the terminal.
terminal-paste-confirm = Paste
terminal-paste-suspicious-warning = This text contains a character that changes reading direction or is invisible.
terminal-search-placeholder = Find in terminal
terminal-search-close = Close search
terminal-unavailable-no-repository = Open a repository to use the terminal
terminal-unavailable-remote = The terminal is not available on a remote repository
terminal-agent-folder-notice = An agent is working in this folder on this computer.
terminal-unavailable-agent-folder = No terminal for this agent folder: its run is in a microVM or is not loaded yet
terminal-tabs-full = No more terminal tabs can be opened. Close one first.
removal-closes-terminal = Terminal tabs in the removed folder are closed first, even if the removal then fails.
terminal-input-rejected = The terminal did not take that input
terminal-agent-run-notice = An agent is working in this repository on this computer.
terminal-vm-shared-notice = The agent can read what you type here, and this shell can read its sign-in. Type no secrets.
terminal-quit-title = Programs are still running in the terminal
terminal-quit-warning = Closing the window ends every program still running in a terminal tab.
terminal-quit-confirm = Close all
terminal-quit-and-discard-warning = Quitting ends every program listed here and discards the unsent text named above.
terminal-link-path-refused = That path is outside the repository, so the link could not be opened
terminal-panel-height-load-failed = The terminal panel size could not be loaded
terminal-panel-height-save-failed = The terminal panel size could not be saved
terminal-vm-no-image-support = This image has no terminal
terminal-vm-run-not-ready = A terminal can be opened while the agent is running, not before and not after
terminal-vm-run-ended = The run ended
terminal-vm-busy = This run already has a terminal
terminal-vm-shell-failed = The virtual machine could not start a shell
terminal-vm-none = This run has no virtual machine
terminal-vm-other-process = This run belongs to another GitVane process
terminal-exited-message = Ended with code {$code}
terminal-signaled-message = Ended by signal {$signal}
terminal-search-match-count = {$index} of {$total}
terminal-watch-notice = Read-only output of the run.
terminal-watch-ended = The run stopped writing
terminal-run-taken-over = The run was taken over in a GitVane terminal. Resume it there
terminal-close-before-giving-back = Close the terminal tabs in this run's folder first
terminal-rename-tab = Rename tab
terminal-paste-lines = { $count ->
    [one] This pastes { $count } line into the terminal.
   *[other] This pastes { $count } lines into the terminal.
}
terminal-paste-invisible = { $count ->
    [one] { $count } character that changes reading direction or is invisible.
   *[other] { $count } characters that change reading direction or are invisible.
}
terminal-removal-running = { $closes } Running there: { $programs }.
