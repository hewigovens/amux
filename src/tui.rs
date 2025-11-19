use std::io;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use ratatui::prelude::*;
use ratatui::widgets::*;

use crate::error::Result;
use crate::tmux::{self, SessionDetail};

struct App {
    sessions: Vec<SessionDetail>,
    selected_index: usize,
    status_message: Option<String>,
    should_quit: bool,
    input_mode: bool,
    input_buffer: String,
}

impl App {
    fn new() -> Result<Self> {
        let sessions = tmux::list_sessions()?;
        Ok(Self {
            sessions,
            selected_index: 0,
            status_message: None,
            should_quit: false,
            input_mode: false,
            input_buffer: String::new(),
        })
    }

    fn refresh_sessions(&mut self) -> Result<()> {
        self.sessions = tmux::list_sessions()?;
        if self.selected_index >= self.sessions.len() && !self.sessions.is_empty() {
            self.selected_index = self.sessions.len() - 1;
        }
        Ok(())
    }

    fn next(&mut self) {
        if !self.sessions.is_empty() {
            self.selected_index = (self.selected_index + 1) % self.sessions.len();
        }
    }

    fn previous(&mut self) {
        if !self.sessions.is_empty() {
            if self.selected_index == 0 {
                self.selected_index = self.sessions.len() - 1;
            } else {
                self.selected_index -= 1;
            }
        }
    }

    fn attach_selected(&mut self) -> Result<()> {
        if let Some(session) = self.sessions.get(self.selected_index) {
            // We need to clean up terminal before attaching
            disable_raw_mode()?;
            io::stdout().execute(LeaveAlternateScreen)?;

            // Attach
            let res = tmux::attach_session(&session.session_name);

            // Restore terminal after attach returns (if it returns)
            io::stdout().execute(EnterAlternateScreen)?;
            enable_raw_mode()?;

            // If attach failed, show error
            if let Err(e) = res {
                self.status_message = Some(format!("Error attaching: {}", e));
            } else {
                // If we successfully attached and returned, refresh list
                self.refresh_sessions()?;
            }
        }
        Ok(())
    }

    fn kill_selected(&mut self) -> Result<()> {
        if let Some(session) = self.sessions.get(self.selected_index) {
            tmux::kill_session(&session.session_name)?;
            self.status_message = Some(format!("Killed session '{}'", session.session_name));
            self.refresh_sessions()?;
        }
        Ok(())
    }

    fn start_new_session(&mut self) -> Result<()> {
        self.input_mode = true;
        self.input_buffer.clear();
        self.status_message = Some("Enter agent name:".to_string());
        Ok(())
    }

    fn submit_input(&mut self) -> Result<()> {
        let agent = self.input_buffer.trim().to_string();
        if !agent.is_empty() {
            // We need to temporarily leave raw mode to let handle_start print if it wants,
            // though handle_start prints to stdout which might mess up TUI.
            // Ideally handle_start should be silent or we capture output.
            // For now, let's just call it. It prints "started in session..."

            // Clean up terminal
            disable_raw_mode()?;
            io::stdout().execute(LeaveAlternateScreen)?;

            let res = crate::cli::handle_start(&agent, None, None, None, false);

            // Restore
            io::stdout().execute(EnterAlternateScreen)?;
            enable_raw_mode()?;

            match res {
                Ok(_) => {
                    self.status_message = Some(format!("Started '{}'", agent));
                    self.refresh_sessions()?;
                }
                Err(e) => {
                    self.status_message = Some(format!("Error: {}", e));
                }
            }
        }
        self.input_mode = false;
        self.input_buffer.clear();
        Ok(())
    }
}

pub fn run() -> Result<()> {
    // Setup terminal
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Create app
    let mut app = App::new()?;

    // Main loop
    loop {
        terminal.draw(|f| ui(f, &app))?;

        if event::poll(Duration::from_millis(250))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    if app.input_mode {
                        match key.code {
                            KeyCode::Enter => {
                                app.submit_input()?;
                            }
                            KeyCode::Esc => {
                                app.input_mode = false;
                                app.status_message = Some("Cancelled".to_string());
                            }
                            KeyCode::Char(c) => {
                                app.input_buffer.push(c);
                            }
                            KeyCode::Backspace => {
                                app.input_buffer.pop();
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Esc => {
                                app.should_quit = true;
                            }
                            KeyCode::Char('j') | KeyCode::Down => {
                                app.next();
                            }
                            KeyCode::Char('k') | KeyCode::Up => {
                                app.previous();
                            }
                            KeyCode::Enter => {
                                app.attach_selected()?;
                                // Force a redraw immediately after return
                                terminal.clear()?;
                            }
                            KeyCode::Char('x') | KeyCode::Delete => {
                                app.kill_selected()?;
                            }
                            KeyCode::Char('n') => {
                                app.start_new_session()?;
                            }
                            KeyCode::Char('r') => {
                                app.refresh_sessions()?;
                                app.status_message = Some("Refreshed".to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        if app.should_quit {
            break;
        }
    }

    // Restore terminal
    disable_raw_mode()?;
    io::stdout().execute(LeaveAlternateScreen)?;

    Ok(())
}

fn ui(f: &mut Frame, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(3)])
        .split(f.area());

    let items: Vec<ListItem> = app
        .sessions
        .iter()
        .map(|session| {
            let name_part = session
                .name
                .as_ref()
                .map(|n| format!("({})", n))
                .unwrap_or_default();

            let cmd = session
                .full_command
                .as_deref()
                .or(session.pane_command.as_deref())
                .unwrap_or("-");

            let content = format!(
                "{} {} - Clients: {} - Cmd: {}",
                session.agent, name_part, session.client_count, cmd
            );

            ListItem::new(content)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("Active Sessions"),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");

    let mut state = ListState::default();
    state.select(Some(app.selected_index));

    f.render_stateful_widget(list, chunks[0], &mut state);

    let status_text = if app.input_mode {
        format!("Enter agent name: {}", app.input_buffer)
    } else if let Some(msg) = &app.status_message {
        msg.clone()
    } else {
        "j/k: Navigate | Enter: Attach | x: Kill | n: New | r: Refresh | q: Quit".to_string()
    };

    let status =
        Paragraph::new(status_text).block(Block::default().borders(Borders::ALL).title("Status"));

    f.render_widget(status, chunks[1]);
}
