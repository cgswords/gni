use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    style::{self, Stylize},
    terminal::{self, ClearType},
};
use inquire::{InquireError, Text};
use std::io::{self, Write};
use std::process::Command;

#[derive(Clone, Copy)]
enum Action {
    SwitchBranch,
    RebaseOntoBranch,
    NewBranch,
    RenameCurrentBranch,
    PushUp,
    RebaseOntoMain,
    CleanupOntoMain,
    Stash,
    PopStash,
    CherryPickFromBranch,
    DeleteMergedBranches,
    Exit,
}

const ACTIONS: &[(Action, &str)] = &[
    (Action::SwitchBranch, "Switch branch"),
    (Action::RebaseOntoBranch, "Rebase onto branch"),
    (Action::NewBranch, "New branch"),
    (Action::RenameCurrentBranch, "Rename current branch"),
    (Action::PushUp, "Push up"),
    (Action::RebaseOntoMain, "Rebase onto main"),
    (Action::CleanupOntoMain, "Cleanup onto main"),
    (Action::Stash, "Stash"),
    (Action::PopStash, "Pop stash"),
    (Action::CherryPickFromBranch, "Cherry-pick from branch"),
    (Action::DeleteMergedBranches, "Delete merged branches"),
    (Action::Exit, "Exit"),
];

enum Selection {
    Selected(usize),
    Interactive(usize),
}

/// RAII guard that restores terminal state on drop.
struct RawModeGuard;

impl RawModeGuard {
    fn activate() -> Self {
        terminal::enable_raw_mode().unwrap();
        let mut stdout = io::stdout();
        execute!(stdout, terminal::Clear(ClearType::All), cursor::Hide).unwrap();
        RawModeGuard
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = execute!(
            stdout,
            cursor::Show,
            terminal::Clear(ClearType::All),
            cursor::MoveTo(0, 0)
        );
        let _ = terminal::disable_raw_mode();
    }
}

/// Action returned `Ok(true)` if it ran a command (should exit),
/// `Ok(false)` if the user cancelled back to the menu.
type ActionResult = Result<bool, String>;

fn main() {
    let labels: Vec<&str> = ACTIONS.iter().map(|(_, label)| *label).collect();

    loop {
        let current = get_current_branch();
        let status_line = get_short_status();
        let header = format!("gni — on {}  {}", current, status_line);

        let Some(selection) = menu_select(&header, &labels, false) else {
            // Esc/q/Ctrl+C on main menu → back to top
            continue;
        };
        let idx = match &selection {
            Selection::Selected(i) | Selection::Interactive(i) => *i,
        };
        let (action, _) = ACTIONS[idx];

        let result = match action {
            Action::SwitchBranch => switch_branch(),
            Action::RebaseOntoBranch => rebase_onto_branch(),
            Action::NewBranch => new_branch(),
            Action::RenameCurrentBranch => rename_branch(&current),
            Action::PushUp => push_up(),
            Action::RebaseOntoMain => rebase_onto_main(),
            Action::CleanupOntoMain => cleanup_onto_main(),
            Action::Stash => stash(),
            Action::PopStash => pop_stash(),
            Action::CherryPickFromBranch => cherry_pick_from_branch(),
            Action::DeleteMergedBranches => delete_merged_branches(),
            Action::Exit => return,
        };

        match result {
            Ok(true) => return,           // command ran, exit
            Ok(false) => continue,        // cancelled, back to menu
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1);
            }
        }
    }
}

/// Show an arrow-key menu. Returns the selection or None if cancelled.
fn menu_select(title: &str, items: &[&str], allow_interactive: bool) -> Option<Selection> {
    if items.is_empty() {
        return None;
    }

    let _guard = RawModeGuard::activate();
    let mut stdout = io::stdout();
    let mut selected: usize = 0;

    loop {
        execute!(stdout, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All)).unwrap();
        execute!(stdout, style::PrintStyledContent(title.bold())).unwrap();

        let hint = if allow_interactive {
            "[Enter/Space] select  [i] interactive rebase  [q/Esc] cancel"
        } else {
            "[Enter/Space] select  [q/Esc] cancel"
        };
        execute!(
            stdout,
            cursor::MoveTo(0, 1),
            style::PrintStyledContent(hint.dark_grey())
        )
        .unwrap();

        for (i, item) in items.iter().enumerate() {
            execute!(stdout, cursor::MoveTo(0, (i + 3) as u16)).unwrap();
            if i == selected {
                execute!(
                    stdout,
                    style::PrintStyledContent(format!("  > {}", item).green().bold())
                )
                .unwrap();
            } else {
                write!(stdout, "    {}", item).unwrap();
            }
        }
        stdout.flush().unwrap();

        if let Ok(Event::Key(KeyEvent {
            code, modifiers, ..
        })) = event::read()
        {
            if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
                return None;
            }
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if selected > 0 {
                        selected -= 1;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if selected + 1 < items.len() {
                        selected += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    return Some(Selection::Selected(selected));
                }
                KeyCode::Char('i') if allow_interactive => {
                    return Some(Selection::Interactive(selected));
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    return None;
                }
                _ => {}
            }
        }
    }
}

/// Prompt for text input. Esc/Ctrl+C cancels back to menu.
fn prompt_input(prompt: &str) -> Option<String> {
    match Text::new(prompt).prompt() {
        Ok(val) => {
            let trimmed = val.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        Err(InquireError::OperationCanceled | InquireError::OperationInterrupted) => None,
        Err(e) => {
            eprintln!("Input error: {}", e);
            None
        }
    }
}

fn validate_branch_name(name: &str) -> Result<(), String> {
    if name.starts_with('-') {
        return Err(format!("Invalid branch name: '{}' (cannot start with '-')", name));
    }
    if name.contains(char::is_whitespace) {
        return Err(format!("Invalid branch name: '{}' (cannot contain spaces)", name));
    }
    if name.contains("..") || name.contains("~") || name.contains("^") || name.contains(':') {
        return Err(format!("Invalid branch name: '{}' (contains invalid characters)", name));
    }
    Ok(())
}

// ── Git helpers ──

/// Run a git command and capture stdout. Returns an error if git exits non-zero.
fn git_output(args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run git: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("git {} failed: {}", args[0], stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn get_local_branches() -> Vec<String> {
    git_output(&["branch", "--format=%(refname:short)"])
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn get_current_branch() -> String {
    git_output(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default()
}

fn get_short_status() -> String {
    git_output(&["status", "-sb", "--porcelain"])
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

fn get_default_branch() -> String {
    if let Ok(remote_head) = git_output(&["symbolic-ref", "refs/remotes/origin/HEAD", "--short"]) {
        if !remote_head.is_empty() {
            return remote_head
                .strip_prefix("origin/")
                .unwrap_or(&remote_head)
                .to_string();
        }
    }
    let branches = get_local_branches();
    if branches.iter().any(|b| b == "main") {
        "main".to_string()
    } else if branches.iter().any(|b| b == "master") {
        "master".to_string()
    } else {
        "main".to_string()
    }
}

/// Fetch the default branch from origin and return (default_name, remote_ref).
fn fetch_default_branch() -> Result<(String, String), String> {
    let default = get_default_branch();
    let status = Command::new("git")
        .args(["fetch", "origin", &default])
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| format!("failed to run git fetch: {}", e))?;
    if !status.success() {
        return Err("git fetch failed".to_string());
    }
    let remote_ref = format!("origin/{}", default);
    Ok((default, remote_ref))
}

fn run_git(args: &[&str]) -> Result<(), String> {
    let status = Command::new("git")
        .args(args)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| format!("failed to run git: {}", e))?;
    if !status.success() {
        return Err(format!(
            "git {} exited with code {}",
            args[0],
            status.code().unwrap_or(-1)
        ));
    }
    Ok(())
}

fn run_git_status(args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Present a branch selection menu, returning the chosen branch name and selection type.
fn pick_branch(title: &str, allow_interactive: bool) -> Option<(String, Selection)> {
    let branches = get_local_branches();
    if branches.is_empty() {
        println!("No local branches found.");
        return None;
    }
    let refs: Vec<&str> = branches.iter().map(|s| s.as_str()).collect();
    menu_select(title, &refs, allow_interactive)
        .map(|sel| {
            let idx = match &sel {
                Selection::Selected(i) | Selection::Interactive(i) => *i,
            };
            (branches[idx].clone(), sel)
        })
}

// ── Actions ──

fn switch_branch() -> ActionResult {
    let Some((branch, _)) = pick_branch("Switch to branch", false) else {
        return Ok(false);
    };
    println!("$ git switch {}", branch);
    run_git(&["switch", &branch])?;
    Ok(true)
}

fn rebase_onto_branch() -> ActionResult {
    let Some((branch, sel)) = pick_branch("Rebase onto branch  (i = interactive)", true) else {
        return Ok(false);
    };
    match sel {
        Selection::Interactive(_) => {
            println!("$ git rebase -i {}", branch);
            run_git(&["rebase", "-i", &branch])?;
        }
        Selection::Selected(_) => {
            println!("$ git rebase {}", branch);
            run_git(&["rebase", &branch])?;
        }
    }
    Ok(true)
}

fn new_branch() -> ActionResult {
    let Some(name) = prompt_input("New branch name:") else {
        return Ok(false);
    };
    validate_branch_name(&name)?;
    println!("$ git switch -c {}", name);
    run_git(&["switch", "-c", &name])?;
    Ok(true)
}

fn rename_branch(current: &str) -> ActionResult {
    let Some(name) = prompt_input(&format!("Rename '{}' to:", current)) else {
        return Ok(false);
    };
    validate_branch_name(&name)?;
    println!("$ git branch -m {}", name);
    run_git(&["branch", "-m", &name])?;
    Ok(true)
}

fn push_up() -> ActionResult {
    let branch = get_current_branch();
    println!("$ git push -u origin {}", branch);
    run_git(&["push", "-u", "origin", &branch])?;
    Ok(true)
}

fn rebase_onto_main() -> ActionResult {
    let (_default, remote_ref) = fetch_default_branch()?;
    println!("$ git rebase {}", remote_ref);
    run_git(&["rebase", &remote_ref])?;
    Ok(true)
}

fn cleanup_onto_main() -> ActionResult {
    let (default, remote_ref) = fetch_default_branch()?;

    let merge_base = git_output(&["merge-base", &remote_ref, "HEAD"])?;
    if merge_base.is_empty() {
        return Err(format!("Could not find merge-base with {}", remote_ref));
    }

    let short = &merge_base[..8.min(merge_base.len())];
    println!("$ git rebase --onto {} {} HEAD", remote_ref, short);
    println!("  (replaying only commits not already in {})", default);
    run_git(&["rebase", "--onto", &remote_ref, &merge_base, "HEAD"])?;
    Ok(true)
}

fn stash() -> ActionResult {
    match prompt_input("Stash message (Enter for default, Esc to cancel):") {
        Some(msg) => {
            println!("$ git stash push -m \"{}\"", msg);
            run_git(&["stash", "push", "-m", &msg])?;
        }
        None => {
            println!("$ git stash push");
            run_git(&["stash", "push"])?;
        }
    }
    Ok(true)
}

fn pop_stash() -> ActionResult {
    let stash_list = git_output(&["stash", "list"]).unwrap_or_default();
    if stash_list.is_empty() {
        println!("No stashes found.");
        return Ok(false);
    }
    let entries: Vec<&str> = stash_list.lines().collect();
    let Some(Selection::Selected(idx)) = menu_select("Pop stash", &entries, false) else {
        return Ok(false);
    };
    let stash_ref = format!("stash@{{{}}}", idx);
    println!("$ git stash pop {}", stash_ref);
    run_git(&["stash", "pop", &stash_ref])?;
    Ok(true)
}

fn cherry_pick_from_branch() -> ActionResult {
    let Some((branch, _)) = pick_branch("Cherry-pick from which branch?", false) else {
        return Ok(false);
    };

    let log = git_output(&["log", &branch, "-20", "--format=%h  %s"])?;
    if log.is_empty() {
        println!("No commits found on {}", branch);
        return Ok(false);
    }
    let commits: Vec<&str> = log.lines().collect();
    let Some(Selection::Selected(cidx)) = menu_select(
        &format!("Pick a commit from {}", branch),
        &commits,
        false,
    ) else {
        return Ok(false);
    };
    let hash = commits[cidx].split_whitespace().next().unwrap();
    println!("$ git cherry-pick {}", hash);
    run_git(&["cherry-pick", hash])?;
    Ok(true)
}

fn delete_merged_branches() -> ActionResult {
    let (_default, remote_ref) = fetch_default_branch()?;
    let current = get_current_branch();

    let merged_output =
        git_output(&["branch", "--merged", &remote_ref, "--format=%(refname:short)"])?;
    let merged: Vec<String> = merged_output
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|b| !b.is_empty() && b != "master" && b != "main" && b != &current)
        .collect();

    if merged.is_empty() {
        println!("No merged branches to clean up.");
        return Ok(false);
    }

    println!("Branches fully merged into {}:", remote_ref);
    for b in &merged {
        println!("  - {}", b);
    }
    println!();

    let Some(answer) = prompt_input(&format!("Delete all {} branches? [y/N]", merged.len()))
    else {
        return Ok(false);
    };

    if answer.to_lowercase() == "y" {
        for b in &merged {
            println!("$ git branch -d {}", b);
            run_git_status(&["branch", "-d", b]);
        }
        println!("Done.");
    } else {
        let labels: Vec<&str> = merged.iter().map(|s| s.as_str()).collect();
        loop {
            let Some(Selection::Selected(idx)) =
                menu_select("Delete branch (q to stop)", &labels, false)
            else {
                break;
            };
            let branch = &merged[idx];
            println!("$ git branch -d {}", branch);
            run_git_status(&["branch", "-d", branch]);
        }
    }
    Ok(true)
}
