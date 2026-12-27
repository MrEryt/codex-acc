use crate::{
    store::{Auth, Profiles, Store},
    usage::{Batch, Usage, Window, interval, now},
};
use anyhow::Result;
use crossterm::style::{Color, ResetColor, SetForegroundColor};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, IsTerminal, Write, stdout};
use std::{collections::BTreeMap, time::Duration};

#[derive(Clone, Copy, PartialEq)]
pub enum Action<'a> {
    Switch(&'a str),
    Rename(&'a str),
    Remove(&'a str),
    Login(&'a str),
    Add,
    Quit,
}

struct Terminal;
impl Terminal {
    fn open() -> Result<Option<Self>> {
        if !io::stdin().is_terminal()
            || !stdout().is_terminal()
            || std::env::var("TERM").as_deref() == Ok("dumb")
        {
            return Ok(None);
        }
        terminal::enable_raw_mode()?;
        let guard = Self;
        execute!(stdout(), EnterAlternateScreen, Hide)?;
        Ok(Some(guard))
    }

    fn draw(&self, title: &str, footer: &str) -> Result<(usize, usize)> {
        let (cols, rows) = terminal::size().unwrap_or((80, 24));
        let width = if cols == 0 { 80 } else { cols as usize }.max(5) - 1;
        let height = if rows == 0 { 24 } else { rows as usize }.max(5);
        queue!(
            stdout(),
            Hide,
            Clear(ClearType::All),
            MoveTo(0, 0),
            SetAttribute(Attribute::Bold),
            Print(clip(title, width)),
            SetAttribute(Attribute::Reset),
            MoveTo(0, height as u16 - 1),
            Print(clip(footer, width))
        )?;
        Ok((width, height))
    }

    fn key(&self) -> Result<(Key, KeyModifiers)> {
        stdout().flush()?;
        loop {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Key::Char('j') {
                        return Ok((Key::Enter, KeyModifiers::NONE));
                    }
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, Key::Char('c' | 'd'))
                    {
                        return Ok((Key::Esc, KeyModifiers::NONE));
                    }
                    return Ok((key.code, key.modifiers));
                }
                Event::Resize(..) => return Ok((Key::Null, KeyModifiers::NONE)),
                _ => {}
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            SetAttribute(Attribute::Reset),
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

fn clip(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut remaining = width;
    text.chars()
        .take_while(|c| {
            let cells = c.width().unwrap_or(0);
            if cells > remaining {
                return false;
            }
            remaining -= cells;
            true
        })
        .collect()
}

pub fn prompt(label: &str) -> Result<String> {
    print!("{label} › ");
    stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

pub fn confirm(question: &str) -> Result<bool> {
    Ok(matches!(
        prompt(&format!("{question} [y/N]"))?
            .to_ascii_lowercase()
            .as_str(),
        "y" | "yes"
    ))
}

fn color(left: u8) -> Color {
    match left {
        0..=19 => Color::Red,
        20..=49 => Color::Yellow,
        _ => Color::Green,
    }
}

fn meter(
    x: usize,
    y: usize,
    window: Option<&Window>,
    loading: bool,
    wide: bool,
    second: bool,
) -> Result<()> {
    queue!(stdout(), MoveTo(x as u16, y as u16))?;
    if loading || window.is_none() {
        queue!(stdout(), Print(if loading { "Loading…" } else { "—" }))?;
        return Ok(());
    }
    let w = window.unwrap();
    let remaining = w.reset.map(|t| t.saturating_sub(now()));
    if remaining == Some(0) {
        queue!(
            stdout(),
            SetForegroundColor(Color::Yellow),
            Print("Expired"),
            ResetColor
        )?;
        return Ok(());
    }
    queue!(stdout(), SetForegroundColor(color(w.left)))?;
    if wide {
        let bars = (w.left as usize + 5) / 10;
        queue!(
            stdout(),
            Print("█".repeat(bars)),
            SetForegroundColor(Color::DarkGrey),
            Print("░".repeat(10 - bars)),
            SetForegroundColor(color(w.left))
        )?;
    }
    queue!(stdout(), Print(format!("{:>3}%", w.left)), ResetColor)?;
    if second && let Some(s) = remaining {
        queue!(
            stdout(),
            MoveTo(x as u16, y as u16 + 1),
            SetForegroundColor(Color::DarkGrey),
            Print(format!("↻ {}", interval(s))),
            ResetColor
        )?;
    }
    Ok(())
}

pub fn choose<'a>(
    store: &Store,
    profiles: &'a Profiles,
    current: Option<&str>,
    live: Option<&Auth>,
    focus: &mut usize,
    invalid: usize,
) -> Result<Action<'a>> {
    let unsaved = live.is_some() && current.is_none();
    let title = if unsaved {
        "Codex · Unsaved session"
    } else {
        "Codex accounts"
    };
    let warning = format!("{invalid} unreadable profile(s). Run codex-acc list for names.");
    let add = if unsaved {
        "Save current session"
    } else if profiles.is_empty() {
        "Sign in to your first account"
    } else {
        "Add account"
    };
    let accounts: Vec<_> = profiles
        .keys()
        .filter(|_| !unsaved)
        .map(|name| (name.as_str(), Some(name.as_str()) == current))
        .collect();
    let mut rows = Vec::new();
    for &(name, current) in &accounts {
        if current {
            rows.push((format!("{name} (current)"), None));
        } else {
            rows.push((name.to_owned(), Some(Action::Switch(name))));
        }
    }
    if !rows.is_empty() {
        rows.push((String::new(), None));
    }
    rows.push((add.to_owned(), Some(Action::Add)));
    rows.push((String::new(), None));
    rows.push(("Quit".into(), Some(Action::Quit)));

    let Some(term) = Terminal::open()? else {
        println!("{title}\n");
        if invalid > 0 {
            eprintln!("{warning}");
        }
        let mut options = vec![];
        for (label, action) in rows {
            if let Some(action) = action {
                options.push(action);
                println!("{:>3}. {label}", options.len());
            } else if label.is_empty() {
                println!();
            } else {
                println!("     {label}");
            }
        }
        println!();
        loop {
            let input = prompt("Enter a number or press Enter to quit")?;
            if matches!(input.as_str(), "" | "q") {
                return Ok(Action::Quit);
            }
            if let Ok(n @ 1..) = input.parse::<usize>()
                && let Some(action) = options.get(n - 1)
            {
                return Ok(*action);
            }
        }
    };

    let mut pos = (*focus).min(rows.len() - 1);
    if rows[pos].0.is_empty() {
        pos = 0
    }
    let mut hidden = store.hidden();
    let mut results: BTreeMap<_, _> = profiles
        .iter()
        .map(|(name, auth)| (name.clone(), Usage::load(store, name, auth)))
        .collect();
    let mut batch = Batch::default();
    let mut details = false;
    let mut notice = (invalid > 0).then_some(warning);
    loop {
        batch.poll(store, &mut results)?;
        let progress = batch.progress();
        let selected = accounts.get(pos).map(|&(n, _)| n);
        let footer = if details {
            "Esc Back"
        } else if accounts.is_empty() {
            "↑↓ Move   Enter Select   Esc Quit"
        } else if hidden {
            "↑↓ Move  Enter  R Refresh all  Ctrl+R Selected  H Show email  E Rename  D Delete  L Login  I Info  Esc"
        } else {
            "↑↓ Move  Enter  R Refresh all  Ctrl+R Selected  H Hide email  E Rename  D Delete  L Login  I Info  Esc"
        };
        let (width, height) = term.draw(title, footer)?;
        if width < footer.len() && !details && !accounts.is_empty() {
            let compact = if hidden {
                "↑↓ Enter  R All  Ctrl+R Selected  H Show  E Edit  D Del  L Login  I Info  Esc"
            } else {
                "↑↓ Enter  R All  Ctrl+R Selected  H Hide  E Edit  D Del  L Login  I Info  Esc"
            };
            queue!(
                stdout(),
                MoveTo(0, height as u16 - 1),
                Clear(ClearType::CurrentLine),
                Print(clip(compact, width))
            )?;
        }
        if details && let Some(n) = selected {
            let a = &profiles[n];
            let u = &results[n];
            let mut lines = vec![
                n.to_owned(),
                a.address(hidden).unwrap_or_default(),
                format!("Plan: {}", plan(a)),
                format!(
                    "Usage limits · {}",
                    if a.api {
                        "N/A for API keys".to_owned()
                    } else if batch.pending(n) {
                        "Loading…".to_owned()
                    } else {
                        u.status("Press Ctrl+R")
                    }
                ),
            ];
            for (i, label) in ["5h", "Weekly"].iter().enumerate() {
                let text = u.window_text(i);
                lines.push(format!("{label}: {text}"));
            }
            for (i, line) in lines.iter().take(height - 3).enumerate() {
                queue!(stdout(), MoveTo(0, i as u16 + 2), Print(clip(line, width)))?;
            }
        } else {
            let wide = width >= 71;
            let col = if wide { 17 } else { 11 };
            let first = if wide {
                (width - 44).min(42)
            } else {
                width.saturating_sub(23).min(28)
            };
            let meters = first >= 14 && !accounts.is_empty();
            if meters {
                queue!(
                    stdout(),
                    MoveTo(first as u16, 0),
                    Print("5h"),
                    MoveTo((first + col) as u16, 0),
                    Print("Weekly")
                )?;
                if wide {
                    queue!(stdout(), MoveTo((first + 2 * col) as u16, 0), Print("Plan"))?;
                }
            }
            let stride = if height >= 9 { 2 } else { 1 };
            let y = |i: usize| i + i.min(accounts.len()) * (stride - 1);
            let available = height - 4;
            let start =
                (y(pos) + if selected.is_some() { stride } else { 1 }).saturating_sub(available);
            for (i, (label, _)) in rows.iter().enumerate() {
                if y(i) < start || y(i) >= start + available || label.is_empty() {
                    continue;
                }
                let row = y(i) - start + 2;
                let second = stride == 2 && row + 1 < height - 2;
                let room = if meters && i < accounts.len() {
                    first - 3
                } else {
                    width - 2
                };
                queue!(stdout(), MoveTo(0, row as u16))?;
                if i == pos {
                    queue!(stdout(), SetAttribute(Attribute::Reverse), Print("› "))?;
                } else {
                    queue!(stdout(), Print("  "))?;
                }
                let mut text = clip(label, room);
                if let Some(&(n, true)) = accounts.get(i)
                    && label.len() > room
                    && room > 10
                {
                    text = format!("{}… (current)", clip(n, room - 11));
                }
                queue!(stdout(), Print(text), SetAttribute(Attribute::Reset))?;
                if let Some(&(n, _)) = accounts.get(i) {
                    let a = &profiles[n];
                    let u = &results[n];
                    if second {
                        let mail = a.address(hidden).unwrap_or_default();
                        queue!(
                            stdout(),
                            MoveTo(2, row as u16 + 1),
                            SetForegroundColor(Color::DarkGrey),
                            Print(clip(&mail, room)),
                            ResetColor
                        )?;
                    }
                    if meters {
                        if u.login && !batch.pending(n) {
                            queue!(
                                stdout(),
                                MoveTo(first as u16, row as u16),
                                SetForegroundColor(Color::Yellow),
                                Print("Login required"),
                                ResetColor
                            )?;
                        } else {
                            for (j, window) in u.windows.iter().enumerate() {
                                meter(
                                    first + j * col,
                                    row,
                                    window.as_ref(),
                                    batch.pending(n),
                                    wide,
                                    second,
                                )?;
                            }
                        }
                        if wide {
                            queue!(
                                stdout(),
                                MoveTo((first + 2 * col) as u16, row as u16),
                                Print(clip(plan(a), width - first - 2 * col))
                            )?;
                        }
                    }
                }
            }
            let status = notice.take().or(progress.clone()).or_else(|| {
                selected.map(|n| {
                    format!(
                        "Usage limits · {}",
                        if profiles[n].api {
                            "N/A for API keys".to_string()
                        } else {
                            results[n].status("Press Ctrl+R")
                        }
                    )
                })
            });
            if let Some(status) = status {
                if status.contains('⚠')
                    || status.contains("failed")
                    || status.contains("Reset passed")
                {
                    queue!(stdout(), SetForegroundColor(Color::Yellow))?;
                }
                queue!(
                    stdout(),
                    MoveTo(0, height as u16 - 2),
                    Print(clip(&status, width)),
                    ResetColor
                )?;
            }
        }
        stdout().flush()?;
        if !event::poll(Duration::from_millis(if progress.is_some() {
            100
        } else {
            10000
        }))? {
            continue;
        }
        let (key, modifiers) = term.key()?;
        let key = match key {
            Key::Char(c) => Key::Char(c.to_ascii_lowercase()),
            k => k,
        };
        let refresh_selected = key == Key::Char('r') && modifiers.contains(KeyModifiers::CONTROL);
        if details && !refresh_selected {
            if matches!(key, Key::Esc | Key::Char('i' | 'q') | Key::Enter) {
                details = false
            }
            continue;
        }
        *focus = pos;
        let step = match key {
            Key::Esc | Key::Char('q') => return Ok(Action::Quit),
            Key::Enter | Key::Char('\n') => {
                if let Some(action) = rows[pos].1 {
                    if let Action::Switch(n) = action
                        && results[n].login
                    {
                        return Ok(Action::Login(n));
                    }
                    return Ok(action);
                }
                continue;
            }
            Key::Char('h') => {
                store.toggle()?;
                hidden = !hidden;
                continue;
            }
            Key::Char('r') if progress.is_none() && !accounts.is_empty() => {
                let only = if refresh_selected {
                    let Some(name) = selected else { continue };
                    Some(name)
                } else {
                    None
                };
                let fresh = store.profiles()?;
                let session = store.live()?;
                anyhow::ensure!(
                    fresh.len() == profiles.len()
                        && profiles
                            .iter()
                            .all(|(n, a)| fresh.get(n).is_some_and(|b| a.matches(b)))
                        && session.as_ref().and_then(|a| a.find(&fresh)) == current,
                    "Sessions changed. Reopen codex-acc."
                );
                batch = Batch::start(&fresh, current, session.as_ref(), only);
                continue;
            }
            Key::Up | Key::Char('k') => rows.len() - 1,
            Key::Down | Key::Char('j') => 1,
            _ => {
                if let Some(n) = selected {
                    match key {
                        Key::Char('e') => return Ok(Action::Rename(n)),
                        Key::Char('d') if Some(n) == current => {
                            notice = Some(
                                "Switch accounts before removing the active profile.".to_owned(),
                            );
                        }
                        Key::Char('d') => return Ok(Action::Remove(n)),
                        Key::Char('l') => return Ok(Action::Login(n)),
                        Key::Char('i') => details = true,
                        _ => {}
                    }
                }
                continue;
            }
        };
        loop {
            pos = (pos + step) % rows.len();
            if !rows[pos].0.is_empty() {
                break;
            }
        }
    }
}

pub fn plan(auth: &Auth) -> &str {
    if auth.api {
        "API key"
    } else {
        auth.plan.as_deref().unwrap_or("—")
    }
}

pub fn name(store: &Store) -> Result<Option<String>> {
    let Some(term) = Terminal::open()? else {
        loop {
            let name = prompt("Account name (Enter to cancel)")?;
            if name.is_empty() || name.contains('\x1b') {
                return Ok(None);
            }
            match store.available(&name) {
                Ok(()) => return Ok(Some(name)),
                Err(err) => println!("{err}"),
            }
        }
    };
    let mut name = String::new();
    let mut error = String::new();
    let mut cursor: usize = 0;
    loop {
        let (width, _) = term.draw("Account name", "Enter Confirm   Esc Cancel")?;
        let start = cursor.saturating_sub(width - 3);
        queue!(
            stdout(),
            MoveTo(0, 1),
            Print("› "),
            Print(clip(&name[start..], width - 2)),
            MoveTo(0, 2),
            Print(clip(&error, width)),
            MoveTo((cursor - start + 2) as u16, 1),
            Show
        )?;
        let (key, _) = term.key()?;
        error.clear();
        match key {
            Key::Esc => return Ok(None),
            Key::Enter | Key::Char('\n') => {
                let input = name.trim();
                if input.is_empty() {
                    return Ok(None);
                }
                match store.available(input) {
                    Ok(()) => return Ok(Some(input.to_owned())),
                    Err(err) => error = err.to_string(),
                }
            }
            Key::Left => cursor = cursor.saturating_sub(1),
            Key::Right => cursor = (cursor + 1).min(name.len()),
            Key::Home => cursor = 0,
            Key::End => cursor = name.len(),
            Key::Backspace if cursor > 0 => {
                cursor -= 1;
                name.remove(cursor);
            }
            Key::Delete if cursor < name.len() => {
                name.remove(cursor);
            }
            Key::Char(c) if c.is_ascii_graphic() || c == ' ' => {
                name.insert(cursor, c);
                cursor += 1;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_by_terminal_width() {
        assert_eq!(clip("a界b", 2), "a");
        assert_eq!(clip("a界b", 3), "a界");
        assert_eq!(clip("e\u{301}b", 1), "e\u{301}");
    }

    #[test]
    fn thresholds() {
        for (n, c) in [
            (0, Color::Red),
            (19, Color::Red),
            (20, Color::Yellow),
            (49, Color::Yellow),
            (50, Color::Green),
            (100, Color::Green),
        ] {
            assert_eq!(color(n), c)
        }
    }
}
