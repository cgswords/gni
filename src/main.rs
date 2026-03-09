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

fn main() {
    loop {
        match branch_view() {
            ViewResult::Exit => return,
            ViewResult::Acted => return,
            ViewResult::Back => continue,
            ViewResult::Error(e) => {
                eprintln!("{}", e);
                std::process::exit(1);
            }
        }
    }
}

enum ViewResult {
    Exit,
    Acted,
    Back,
    Error(String),
}

fn branch_view() -> ViewResult {
    let _guard = RawModeGuard::activate();
    let mut stdout = io::stdout();

    let mut selected: usize = 0;

    loop {
        let current = get_current_branch();
        let branches = get_local_branches();
        if branches.is_empty() {
            drop(_guard);
            eprintln!("No local branches found.");
            return ViewResult::Exit;
        }

        // Clamp selection
        if selected >= branches.len() {
            selected = branches.len() - 1;
        }

        // Draw
        execute!(stdout, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All)).unwrap();

        let status_line = get_short_status();
        let header = format!("gni — on {}  {}", current, status_line);
        execute!(stdout, style::PrintStyledContent(header.bold())).unwrap();

        // Key hints
        let hints = [
            "[s]witch  [r]ebase  [i]nteractive rebase  re[b]ase onto main",
            "[n]ame  [p]ush up  [c]herry-pick  [d]elete merged  [x/Esc] exit",
        ];
        for (row, hint) in hints.iter().enumerate() {
            execute!(
                stdout,
                cursor::MoveTo(0, (row + 1) as u16),
                style::PrintStyledContent(hint.dark_grey())
            )
            .unwrap();
        }

        // Branch list
        let list_start = 4u16;
        for (i, branch) in branches.iter().enumerate() {
            execute!(stdout, cursor::MoveTo(0, list_start + i as u16)).unwrap();
            let is_current = branch == &current;
            let marker = if is_current { "* " } else { "  " };

            if i == selected {
                execute!(
                    stdout,
                    style::PrintStyledContent(
                        format!("  > {}{}", marker, branch).green().bold()
                    )
                )
                .unwrap();
            } else {
                let line = format!("    {}{}", marker, branch);
                if is_current {
                    execute!(stdout, style::PrintStyledContent(line.cyan())).unwrap();
                } else {
                    write!(stdout, "{}", line).unwrap();
                }
            }
        }
        stdout.flush().unwrap();

        // Read input
        let Ok(Event::Key(KeyEvent {
            code, modifiers, ..
        })) = event::read()
        else {
            continue;
        };

        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return ViewResult::Exit;
        }

        let selected_branch = branches[selected].clone();

        match code {
            // Navigation
            KeyCode::Up | KeyCode::Char('k') => {
                if selected > 0 {
                    selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if selected + 1 < branches.len() {
                    selected += 1;
                }
            }

            // Exit
            KeyCode::Esc | KeyCode::Char('x') | KeyCode::Char('q') => {
                return ViewResult::Exit;
            }

            // Switch
            KeyCode::Char('s') | KeyCode::Enter => {
                if selected_branch == current {
                    continue;
                }
                if !confirm(&_guard, &format!("Switch to '{}'?", selected_branch)) {
                    continue;
                }
                drop(_guard);
                println!("$ git switch {}", selected_branch);
                return match run_git(&["switch", &selected_branch]) {
                    Ok(()) => ViewResult::Acted,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Rebase onto selected
            KeyCode::Char('r') => {
                if !confirm(
                    &_guard,
                    &format!("Rebase onto '{}'?", selected_branch),
                ) {
                    continue;
                }
                drop(_guard);
                println!("$ git rebase {}", selected_branch);
                return match run_git(&["rebase", &selected_branch]) {
                    Ok(()) => ViewResult::Acted,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Interactive rebase onto selected
            KeyCode::Char('i') => {
                if !confirm(
                    &_guard,
                    &format!("Interactive rebase onto '{}'?", selected_branch),
                ) {
                    continue;
                }
                drop(_guard);
                println!("$ git rebase -i {}", selected_branch);
                return match run_git(&["rebase", "-i", &selected_branch]) {
                    Ok(()) => ViewResult::Acted,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Rebase onto main
            KeyCode::Char('b') => {
                let default = get_default_branch();
                if !confirm(
                    &_guard,
                    &format!("Fetch and rebase onto origin/{}?", default),
                ) {
                    continue;
                }
                drop(_guard);
                return match fetch_and_rebase_main() {
                    Ok(()) => ViewResult::Acted,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Rename current branch
            KeyCode::Char('n') => {
                drop(_guard);
                let result = rename_branch(&current);
                return match result {
                    Ok(true) => ViewResult::Acted,
                    Ok(false) => ViewResult::Back,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Push up
            KeyCode::Char('p') => {
                if !confirm(&_guard, &format!("Push '{}' to origin?", current)) {
                    continue;
                }
                drop(_guard);
                println!("$ git push -u origin {}", current);
                return match run_git(&["push", "-u", "origin", &current]) {
                    Ok(()) => ViewResult::Acted,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Cherry-pick from selected branch
            KeyCode::Char('c') => {
                drop(_guard);
                let result = cherry_pick_from(&selected_branch);
                return match result {
                    Ok(true) => ViewResult::Acted,
                    Ok(false) => ViewResult::Back,
                    Err(e) => ViewResult::Error(e),
                };
            }

            // Delete merged branches
            KeyCode::Char('d') => {
                drop(_guard);
                let result = delete_merged_branches();
                return match result {
                    Ok(true) => ViewResult::Acted,
                    Ok(false) => ViewResult::Back,
                    Err(e) => ViewResult::Error(e),
                };
            }

            _ => {}
        }
    }
}

/// Show a y/n confirmation in the bottom area. Returns true if confirmed.
/// Redraws the branch view after.
fn confirm(_guard: &RawModeGuard, message: &str) -> bool {
    let mut stdout = io::stdout();
    let (_, rows) = terminal::size().unwrap_or((80, 24));
    let prompt_row = rows - 1;

    // Show prompt
    execute!(stdout, cursor::MoveTo(0, prompt_row)).unwrap();
    execute!(
        stdout,
        style::PrintStyledContent(format!("{} [y/N] ", message).yellow().bold())
    )
    .unwrap();
    stdout.flush().unwrap();

    // Wait for answer
    loop {
        if let Ok(Event::Key(KeyEvent { code, .. })) = event::read() {
            // Clear the prompt line
            execute!(
                stdout,
                cursor::MoveTo(0, prompt_row),
                terminal::Clear(ClearType::CurrentLine)
            )
            .unwrap();
            return match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => true,
                _ => false,
            };
        }
    }
}

/// Prompt for text input (drops raw mode). Esc/Ctrl+C cancels.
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

/// Arrow-key submenu (used for cherry-pick commit selection, stash, etc).
fn menu_select(title: &str, items: &[&str]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }

    let _guard = RawModeGuard::activate();
    let mut stdout = io::stdout();
    let mut selected: usize = 0;

    loop {
        execute!(stdout, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All)).unwrap();
        execute!(stdout, style::PrintStyledContent(title.bold())).unwrap();
        execute!(
            stdout,
            cursor::MoveTo(0, 1),
            style::PrintStyledContent("[Enter] select  [Esc] cancel".dark_grey())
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
                KeyCode::Enter | KeyCode::Char(' ') => return Some(selected),
                KeyCode::Esc | KeyCode::Char('q') => return None,
                _ => {}
            }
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

// ── Actions ──

fn fetch_and_rebase_main() -> Result<(), String> {
    let default = get_default_branch();
    println!("$ git fetch origin {}", default);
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
    println!("$ git rebase {}", remote_ref);
    run_git(&["rebase", &remote_ref])
}

fn rename_branch(current: &str) -> Result<bool, String> {
    let Some(name) = prompt_input(&format!("Rename '{}' to:", current)) else {
        return Ok(false);
    };
    validate_branch_name(&name)?;
    println!("$ git branch -m {}", name);
    run_git(&["branch", "-m", &name])?;
    Ok(true)
}

fn cherry_pick_from(branch: &str) -> Result<bool, String> {
    let log = git_output(&["log", branch, "-20", "--format=%h  %s"])?;
    if log.is_empty() {
        println!("No commits found on {}", branch);
        return Ok(false);
    }
    let commits: Vec<&str> = log.lines().collect();
    let Some(cidx) = menu_select(
        &format!("Pick a commit from {}", branch),
        &commits,
    ) else {
        return Ok(false);
    };
    let hash = commits[cidx].split_whitespace().next().unwrap();
    println!("$ git cherry-pick {}", hash);
    run_git(&["cherry-pick", hash])?;
    Ok(true)
}

fn delete_merged_branches() -> Result<bool, String> {
    let default = get_default_branch();
    println!("$ git fetch origin {}", default);
    let fetch_ok = Command::new("git")
        .args(["fetch", "origin", &default])
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !fetch_ok {
        return Err("git fetch failed".to_string());
    }

    let remote_ref = format!("origin/{}", default);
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
            let Some(idx) = menu_select("Delete branch (q to stop)", &labels) else {
                break;
            };
            let branch = &merged[idx];
            println!("$ git branch -d {}", branch);
            run_git_status(&["branch", "-d", branch]);
        }
    }
    Ok(true)
}
