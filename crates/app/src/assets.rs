//! Icons and artwork, all embedded in the binary.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, SharedString, Styled, Svg, px, svg};

use crate::files::{self, FileIcon};

/// Lucide icons share one file for both of T3 Code's stroke widths.
macro_rules! icons {
    ($($name:ident = $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            fn path(self, stroke: Stroke) -> &'static str {
                match (self, stroke) {
                    $((Self::$name, Stroke::Thin) => concat!("thin/", $file), (Self::$name, Stroke::Regular) => concat!("regular/", $file),)*
                }
            }
        }

        fn icon_file(name: &str) -> Option<&'static str> {
            match name {
                $($file => Some(include_str!(concat!("../assets/icons/", $file, ".svg"))),)*
                _ => None,
            }
        }
    };
}

icons! {
    AlarmClock = "alarm-clock",
    ArrowDown = "arrow-down",
    ArrowDownUp = "arrow-down-up",
    ArrowLeft = "arrow-left",
    ArrowRight = "arrow-right",
    ArrowRightLeft = "arrow-right-left",
    ArrowUp = "arrow-up",
    ArrowUpLeft = "arrow-up-left",
    ArrowUpRight = "arrow-up-right",
    BookOpen = "book-open",
    Bot = "bot",
    Brain = "brain",
    CalendarClock = "calendar-clock",
    ChartColumn = "chart-no-axes-column",
    ChangeAdded = "change-added",
    ChangeDeleted = "change-deleted",
    ChangeModified = "change-modified",
    ChangeMoved = "change-moved",
    Check = "check",
    ChevronDown = "chevron-down",
    ChevronLeft = "chevron-left",
    ChevronRight = "chevron-right",
    ChevronUp = "chevron-up",
    ChevronsDownUp = "chevrons-down-up",
    ChevronsUpDown = "chevrons-up-down",
    Circle = "circle",
    CircleAlert = "circle-alert",
    CircleCheck = "circle-check",
    CircleDashed = "circle-dashed",
    CircleDot = "circle-dot",
    CircleDotDashed = "circle-dot-dashed",
    CirclePlay = "circle-play",
    CircleSlash = "circle-slash",
    CircleStop = "circle-stop",
    CircleX = "circle-x",
    Code = "code",
    CodeXml = "code-xml",
    Copy = "copy",
    CornerLeftUp = "corner-left-up",
    CornerUpRight = "corner-up-right",
    Download = "download",
    Earth = "earth",
    Ellipsis = "ellipsis",
    Eraser = "eraser",
    ExternalLink = "external-link",
    Eye = "eye",
    File = "file",
    FileCode = "file-code-2",
    FileDiff = "file-diff",
    FileText = "file-text",
    Files = "files",
    Folder = "folder",
    FolderClosed = "folder-closed",
    FolderCode = "folder-code",
    FolderGit = "folder-git-2",
    FolderPlus = "folder-plus",
    FolderTree = "folder-tree",
    Gauge = "gauge",
    Gift = "gift",
    GitBranch = "git-branch",
    GitCommit = "git-commit-horizontal",
    GitFork = "git-fork",
    GitMerge = "git-merge",
    Globe = "globe",
    Hammer = "hammer",
    Image = "image",
    Info = "info",
    KeyRound = "key-round",
    Laptop = "laptop",
    LayoutGrid = "layout-grid",
    Link = "link",
    LinkHorizontal = "link-2",
    ListFilter = "list-filter",
    ListTodo = "list-todo",
    LoaderCircle = "loader-circle",
    Lock = "lock",
    Maximize = "maximize-2",
    MessageCircle = "message-circle",
    MessageCircleQuestion = "message-circle-question-mark",
    MessageSquare = "message-square",
    MessageSquareDashed = "message-square-dashed",
    MessageSquarePlus = "message-square-plus",
    MessagesSquare = "messages-square",
    Mic = "mic",
    Minimize = "minimize-2",
    Monitor = "monitor",
    MoveUpRight = "move-up-right",
    OctagonX = "octagon-x",
    PackageOpen = "package-open",
    PanelBottom = "panel-bottom",
    PanelLeft = "panel-left",
    PanelLeftClose = "panel-left-close",
    PanelRight = "panel-right",
    Paperclip = "paperclip",
    PenLine = "pen-line",
    Pencil = "pencil",
    Pin = "pin",
    PinOff = "pin-off",
    Play = "play",
    Plus = "plus",
    PullRequest = "git-pull-request-arrow",
    PullRequestClosed = "git-pull-request-closed",
    PullRequestDraft = "git-pull-request-draft",
    Redo = "redo-2",
    RefreshCw = "refresh-cw",
    Reply = "reply",
    RotateCcw = "rotate-ccw",
    Search = "search",
    Send = "send",
    Server = "server",
    Settings = "settings",
    Shield = "shield",
    ShieldCheck = "shield-check",
    ShieldOff = "shield-off",
    Smartphone = "smartphone",
    SmilePlus = "smile-plus",
    Square = "square",
    SquareMenu = "square-menu",
    SquarePen = "square-pen",
    SquareSplitHorizontal = "square-split-horizontal",
    SquareSplitVertical = "square-split-vertical",
    SquareTerminal = "square-terminal",
    StarFilled = "star-filled",
    Tag = "tag",
    Terminal = "terminal",
    TextWrap = "text-wrap",
    Ticket = "ticket",
    Trash = "trash-2",
    TrendingDown = "trending-down",
    TrendingUp = "trending-up",
    TriangleAlert = "triangle-alert",
    Type = "type",
    Undo = "undo-2",
    UserCheck = "user-check",
    UserPlus = "user-plus",
    UserRound = "user-round",
    UserRoundX = "user-round-x",
    Users = "users",
    WifiOff = "wifi-off",
    Workflow = "workflow",
    Wrench = "wrench",
    X = "x",
    Zap = "zap",
    ZapFilled = "zap-filled",
    Columns = "columns-2",
    FlaskOff = "flask-conical-off",
    MessageSquareOff = "message-square-off",
    Pilcrow = "pilcrow",
    Rows = "rows-3",
    Sliders = "settings-2",
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    /// 1.75, for the app's own buttons and labels.
    Thin,
    /// 2, for a thread's work.
    Regular,
}

macro_rules! brand {
    ($($name:ident = $file:literal),* $(,)?) => {
        /// Logos and status symbols, drawn in one color.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Mark { $($name),* }

        impl Mark {
            fn path(self) -> &'static str {
                match self { $(Self::$name => concat!("brand/", $file),)* }
            }
        }

        fn brand_file(name: &str) -> Option<&'static str> {
            match name {
                $($file => Some(include_str!(concat!("../assets/brand/", $file, ".svg"))),)*
                _ => None,
            }
        }
    };
}

brand! {
    AzureDevOps = "azure-devops",
    Bitbucket = "bitbucket",
    Browser = "browser",
    Claude = "claude",
    Cursor = "cursor",
    Forgejo = "forgejo",
    GitCafe = "gitcafe",
    GitHub = "github",
    GitLab = "gitlab",
    OpenAi = "openai",
    OpenCode = "opencode",
    R3 = "r3-wordmark",
    Resume = "resume",
    Send = "send",
    StatusAlarm = "status-alarm",
    StatusAlert = "status-alert",
    StatusCheck = "status-check",
    StatusHelp = "status-help",
    StatusShield = "status-shield",
    StatusUser = "status-user",
    StatusUserAlert = "status-user-alert",
    TanStack = "tanstack",
}

/// Any picture in one color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    Icon(Icon),
    Mark(Mark),
    File(FileIcon),
}

impl Symbol {
    pub fn path(self) -> &'static str {
        match self {
            Self::Icon(icon) => icon.path(Stroke::Thin),
            Self::Mark(mark) => mark.path(),
            Self::File(file) => file.path(),
        }
    }
}

/// An icon with T3 Code's usual stroke width.
pub fn icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg().path(icon.path(Stroke::Thin)).flex_none().size(px(size)).text_color(color)
}

/// An icon as the steps of a thread show it.
pub fn log_icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg().path(icon.path(Stroke::Regular)).flex_none().size(px(size)).text_color(color)
}

pub fn mark(mark: Mark, size: f32, color: Hsla) -> Svg {
    svg().path(mark.path()).flex_none().size(px(size)).text_color(color)
}

pub fn symbol(symbol: Symbol, size: f32, color: Hsla) -> Svg {
    svg().path(symbol.path()).flex_none().size(px(size)).text_color(color)
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let file = path.split_once('/').and_then(|(folder, name)| match folder {
            "thin" => icon_file(name)
                .map(|file| Cow::Owned(file.replace(r#"stroke-width="2""#, r#"stroke-width="1.75""#).into())),
            "regular" => icon_file(name).map(|file| Cow::Borrowed(file.as_bytes())),
            "brand" => brand_file(name).map(|file| Cow::Borrowed(file.as_bytes())),
            "files" => files::drawing(name).map(|file| Cow::Borrowed(file.as_bytes())),
            _ => None,
        });
        Ok(file)
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
