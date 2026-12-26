use crate::store::Store;
use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, IsTerminal, Write, stdout};

#[derive(Clone, Copy, PartialEq)]
pub enum Action<'a> {
    Switch(&'a str),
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

    fn key(&self) -> Result<Key> {
        stdout().flush()?;
        loop {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Key::Char('j') {
                        return Ok(Key::Enter);
                    }
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, Key::Char('c' | 'd'))
                    {
                        return Ok(Key::Esc);
                    }
                    return Ok(key.code);
                }
                Event::Resize(..) => return Ok(Key::Null),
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
    text.chars().take(width).collect()
}

fn prompt(label: &str) -> Result<String> {
    print!("{label} › ");
    stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

pub fn choose<'a>(title: &str, accounts: &[(&'a str, bool)], add: &str) -> Result<Action<'a>> {
    let mut rows = Vec::new();
    for &(name, current) in accounts {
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

    let mut pos = 0;
    loop {
        let (width, height) = term.draw(title, "↑↓ Move   Enter Select   Esc Quit")?;
        let count = height - 3;
        let start = (pos + 1usize).saturating_sub(count);
        for (i, (label, _)) in rows.iter().enumerate().skip(start).take(count) {
            queue!(stdout(), MoveTo(0, (i - start + 2) as u16))?;
            if i == pos {
                queue!(stdout(), SetAttribute(Attribute::Reverse), Print("› "))?;
            } else {
                queue!(stdout(), Print("  "))?;
            }
            queue!(
                stdout(),
                Print(clip(label, width - 2)),
                SetAttribute(Attribute::Reset)
            )?;
        }
        let step = match term.key()? {
            Key::Esc | Key::Char('q') => return Ok(Action::Quit),
            Key::Enter | Key::Char('\n') => {
                if let Some(action) = rows[pos].1 {
                    return Ok(action);
                }
                continue;
            }
            Key::Up | Key::Char('k') => rows.len() - 1,
            Key::Down | Key::Char('j') => 1,
            _ => continue,
        };
        loop {
            pos = (pos + step) % rows.len();
            if !rows[pos].0.is_empty() {
                break;
            }
        }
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
        let key = term.key()?;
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
