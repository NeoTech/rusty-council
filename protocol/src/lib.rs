//! What both screens can ask for, and what the server and the browser say to
//! each other.
//!
//! [`Command`] is every action council has. The terminal screen and the browser
//! send the same ones. Forms and lists are described by the server, so the
//! browser only draws them.

use serde::{Deserialize, Serialize};

/// A pop-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Dialog {
    NewMember,
    EditMember(String),
    /// A member's `agent.md`.
    Definition(String),
    Folder,
    /// With this team highlighted.
    Teams(Option<String>),
    Settings,
    /// A new connection, or this one.
    Connection(Option<String>),
    Tool(Option<String>),
    PanelForm(Option<String>),
    /// How guests reach the room.
    Access,
    /// The list of panels.
    Panels,
    Rewind,
    Invite { name: String, link: String },
    /// Asked before the server is stopped from a browser.
    Shutdown,
}

/// Something that can be removed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Thing {
    Member,
    Connection,
    Tool,
    Panel,
    SavedTeam,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// A line as typed: a message or a `/command`.
    Line(String),
    /// Put this in the input, to be finished.
    Prepare(String),
    Open(Dialog),
    /// Stop all running turns.
    Stop,
    /// Start over from this message.
    Rewind(u64),
    Remove(Thing, String),
    AddTeam { name: String, plan: String },
    /// Take a team's members out of this room.
    RemoveTeam(String),
    NextPanelKey,
    /// `confirmed` once the warning about the work folder has been seen.
    ShowPanel { name: String, confirmed: bool },
    HidePanel,
    /// Look at another open panel, as it is.
    SwitchPanel(String),
    NextPanel,
    /// Show all open panels side by side, or one at a time.
    TilePanels,
    /// End a panel's program.
    StopPanel(String),
    /// Between right of the chat and below it.
    MovePanel,
    ZoomPanel,
    Shutdown,
}

/// How to colour something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Tone {
    #[default]
    Normal,
    Faint,
    Good,
    Warn,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    pub command: Command,
    /// Ask this before doing it.
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Row {
    Heading(String),
    Text(String, Tone),
    /// Text to copy, such as an invite link.
    Copy(String),
    Entry { title: String, detail: String, status: String, tone: Tone, buttons: Vec<Button> },
    Buttons(Vec<Button>),
}

/// A list pop-up: settings, teams, panels, rewind, invite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Which field of the form this is.
    pub index: usize,
    pub label: String,
    pub value: String,
    /// Values to pick from.
    pub choices: Vec<String>,
    /// Whether other text may be typed.
    pub typed: bool,
    /// A checkbox with this text; `value` is "x" when ticked.
    pub check: Option<String>,
    /// A heading above this field.
    pub heading: String,
    pub multiline: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Form {
    pub title: String,
    /// Changes when another form replaces this one.
    pub id: u64,
    /// Every field's value, shown or not, by index.
    pub values: Vec<String>,
    /// The fields to show.
    pub fields: Vec<Field>,
    pub notes: Vec<(String, Tone)>,
    pub save: String,
    /// Offer to check what is described.
    pub test: bool,
    pub buttons: Vec<Button>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum FormAction {
    /// A choice or checkbox at this index changed.
    Changed(usize),
    Save,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Presence {
    Idle,
    Working,
    Waiting,
    Joining,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub name: String,
    /// Connection and model.
    pub detail: String,
    pub presence: Presence,
    /// What it is doing, if working.
    pub doing: String,
    pub color: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Working {
    pub name: String,
    pub color: u8,
    pub time: String,
    pub doing: String,
    pub quiet: String,
}

/// An open panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub name: String,
    /// Who is typing, or how the program ended.
    pub note: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub members: Vec<Member>,
    pub working: Vec<Working>,
    pub busy: bool,
    pub status: String,
    /// Permission checks are off.
    pub alarm: bool,
    /// The work folder's name, empty if none.
    pub folder: String,
    /// The open panels. A screen shows one of them, or all when tiled.
    pub panels: Vec<Panel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    You,
    Member,
    Guest,
    Summary,
    Passed,
    Error,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub who: String,
    pub color: u8,
    pub kind: Kind,
    pub text: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub value: String,
    pub detail: String,
    /// The input after Tab, or after Enter when that only fills in.
    pub filled: String,
    /// Enter sends `filled` instead of waiting.
    pub run: bool,
}

/// The pop-up above the input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    /// The input this was made for.
    pub input: String,
    pub usage: String,
    pub items: Vec<Suggestion>,
    /// Whether the first item is highlighted before any arrow key.
    pub auto: bool,
}

/// Server to browser. Terminal output goes as binary frames instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToBrowser {
    State(State),
    Chat(Vec<Message>),
    /// The watched member's activity.
    Activity { name: String, lines: Vec<(String, Tone)> },
    Menu(Option<Menu>),
    Sheet(Option<Sheet>),
    Form(Option<Form>),
    SetInput(String),
    /// Look at this member's activity, or back at the chat.
    Watch(Option<String>),
    /// The panel to look at; its screen follows from the start.
    Show(Option<String>),
    MovePanel,
    ZoomPanel,
    Tiled(bool),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToServer {
    Run(Command),
    Complete(String),
    /// The pop-up was dismissed.
    Close,
    Form { values: Vec<String>, action: FormAction },
    Watch(Option<String>),
    /// Whether typing goes to the panel.
    Typing(bool),
    Input { panel: String, text: String },
    Resize { panel: String, rows: u16, columns: u16 },
}

/// Where each of `count` panels goes in an area, as `[x, y, width, height]`:
/// the grid whose cells come closest to the size a program likes. A short last
/// row is shared out between those in it.
pub fn tiles(count: usize, width: u32, height: u32, liked: (u32, u32)) -> Vec<[u32; 4]> {
    let fit = |columns: u32| {
        let rows = (count as u32).div_ceil(columns);
        (width / columns * 1000 / liked.0).min(height / rows * 1000 / liked.1)
    };
    // On a tie, side by side: terminals are better narrow than short.
    let columns = (1..=count as u32).max_by_key(|c| (fit(*c), *c)).unwrap_or(1);
    let rows = (count as u32).div_ceil(columns);
    (0..count as u32)
        .map(|n| {
            let row = n / columns;
            let here = if row + 1 == rows { count as u32 - row * columns } else { columns };
            let at = n % columns;
            let (x, y) = (width * at / here, height * row / rows);
            [x, y, width * (at + 1) / here - x, height * (row + 1) / rows - y]
        })
        .collect()
}
