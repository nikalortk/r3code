//! The card with a thread's computer, folder, branch and pull requests.

use std::sync::Arc;

use gpui::{
    Div, FontWeight, Hsla, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::Changes,
    model::{Environment, Project, PullRequest, RunStatus, ThreadShell},
    shell::Shell,
    side_chat::of_thread,
    sidebar::shown_pull_request,
    theme::css::Part,
};

use crate::{
    assets::{Icon, icon},
    header,
    landing::Settings,
    panes::{Act, OnAct, on_click},
    right_panel::Surface,
    theme::{Fonts, fade, styled, theme},
    ui::{self, grouped},
};

pub const WIDTH: f32 = 280.;
/// The card's distance from the window and the header.
pub const GAP: f32 = 12.;
/// In lower windows there is no room for the card next to the thread.
pub const LOWEST_WINDOW: f32 = header::HEIGHT + 2. * GAP + 160.;

/// The space inside of the card's border, next to its icons.
const INSET: f32 = 19.;
/// Where labels start.
const TEXT: f32 = 45.;

fn label_color() -> Hsla {
    fade(theme().foreground, 0.8)
}

/// Everything a card shows, in groups with a line between them.
fn card(sections: impl IntoIterator<Item = Div>) -> Stateful<Div> {
    let sections = sections.into_iter().enumerate().map(|(index, section)| {
        section
            .flex()
            .flex_none()
            .flex_col()
            .pt(px(8.))
            .pb(px(10.))
            .when(index > 0, |section| section.border_t_1().border_color(theme().divider))
    });
    let card = div().border_1().border_color(theme().popover_edge).bg(theme().popover);
    styled(card, Part::Details)
        .id("details-card")
        .flex()
        .flex_col()
        .max_h_full()
        .overflow_y_scroll()
        .rounded(px(theme().corner(Part::Details, 16.)))
        .text_size(px(13.))
        .line_height(px(19.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(label_color())
        .children(sections)
}

/// Where the card is on the page.
pub fn place_card(card: Stateful<Div>) -> Div {
    div().absolute().top(px(header::HEIGHT + GAP)).right(px(GAP)).bottom(px(GAP)).w(px(WIDTH)).child(card)
}

fn row(symbol: Icon, color: Hsla, label: impl Into<SharedString>) -> Div {
    // Computers are drawn a little larger, the plus a little smaller.
    let (inset, side) = match symbol {
        Icon::Laptop | Icon::Monitor | Icon::Server | Icon::Smartphone => (INSET - 1., 18.),
        Icon::Plus => (INSET, 14.),
        _ => (INSET, 16.),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.))
        .pl(px(inset))
        .pr(px(INSET))
        .child(icon(symbol, side, color))
        .child(ui::cut_off(label).flex_1().ml(px(TEXT - inset - side)))
}

fn menu_row(symbol: Icon, label: impl Into<SharedString>) -> Div {
    row(symbol, theme().muted, label).pr(px(16.)).child(icon(Icon::ChevronDown, 16., theme().muted))
}

/// The computer and the folder that a thread works in, and what to do with it. Folders without
/// git have no row of their own.
fn place(environment: Option<&Arc<Environment>>, folder: Option<Div>) -> Div {
    let computer = environment.map(|environment| {
        let machine = ui::machine_icon(environment.platform.machine.as_deref());
        row(machine, theme().muted, ui::shared(&environment.label))
            .text_color(theme().muted)
            .when(folder.is_none(), |row| row.child(icon(Icon::Folder, 16., theme().muted)))
    });
    div().children(computer).children(folder).child(menu_row(Icon::FolderClosed, "Open in Files")).child(row(
        Icon::Plus,
        label_color(),
        "Add project script",
    ))
}

/// The card of a thread that does not exist yet.
pub fn new_thread_card(environment: Option<&Arc<Environment>>, settings: &Settings) -> Stateful<Div> {
    let folder = settings.folder.clone().map(|(symbol, label)| menu_row(symbol, label));
    let branch = settings.branch.clone().map(|label| div().child(menu_row(Icon::GitBranch, label)));
    card([Some(place(environment, folder)), branch].into_iter().flatten())
}

pub fn thread_card(
    thread: &ThreadShell,
    project: Option<&Arc<Project>>,
    shell: &Shell,
    environment: Option<&Arc<Environment>>,
    changes: Option<&Changes>,
    on_act: &OnAct,
    fonts: &Fonts,
) -> Stateful<Div> {
    let worktree = thread.worktree_path.as_deref().and_then(|path| path.rsplit('/').find(|part| !part.is_empty()));
    let has_git = thread.branch.is_some() || project.is_some_and(|project| project.repository_identity.is_some());
    let folder = match worktree {
        Some(name) => Some(row(Icon::FolderGit, theme().muted, SharedString::from(name.to_owned()))),
        None => has_git.then(|| row(Icon::Folder, theme().muted, "Local checkout")),
    };
    let folder = folder.map(|folder| folder.text_color(theme().muted));
    // The folder may be on another branch by now.
    let branch = changes.and_then(|changes| changes.branch.as_ref()).or(thread.branch.as_ref());
    let pull_request = shown_pull_request(thread);
    let has_work = branch.is_some() || pull_request.is_some() || changes.is_some();
    let work = has_work.then(|| {
        div()
            .when_some(branch, |work, branch| work.child(menu_row(Icon::GitBranch, ui::shared(branch))))
            .when_some(pull_request, |work, pull_request| work.child(pull_request_row(pull_request, on_act)))
            .when_some(changes, |work, changes| work.child(changes_row(changes, fonts)))
    });
    let side_chats: Vec<_> = of_thread(shell, &thread.id).collect();
    let chats = (!side_chats.is_empty()).then(|| {
        let title = match side_chats.iter().filter(|chat| status_of(chat).is_unfinished()).count() {
            0 => "Side chats".into(),
            running => SharedString::from(format!("Side chats · {running} running")),
        };
        div()
            .child(div().flex().flex_none().items_center().h(px(32.)).mb(px(4.)).pl(px(18.)).child(note(title)))
            .children(side_chats.into_iter().map(|chat| side_chat_row(chat, on_act)))
    });
    card([Some(place(environment, folder)), work, chats].into_iter().flatten())
}

fn note(text: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(11.)).line_height(px(16.)).text_color(theme().muted).child(text.into())
}

/// A click opens it next to the thread.
fn pull_request_row(pull_request: &PullRequest, on_act: &OnAct) -> Stateful<Div> {
    let (symbol, color) = ui::pull_request_look(pull_request);
    let title =
        pull_request.snapshot.as_ref().map(|snapshot| ui::shared(&snapshot.title)).filter(|title| !title.is_empty());
    let number = SharedString::from(format!("#{}", pull_request.number));
    let row =
        div().flex().flex_none().pl(px(INSET)).pr(px(18.)).pt(px(8.)).pb(px(6.)).child(icon(symbol, 16., color)).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .ml(px(TEXT - INSET - 16.))
                .line_height(px(18.))
                .child(div().line_clamp(2).text_ellipsis().child(title.unwrap_or_else(|| number.clone())))
                .child(
                    div()
                        .ml(px(-1.))
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme().muted)
                        .child(number),
                ),
        );
    row.id("pull-request")
        .cursor_pointer()
        .hover(|style| style.bg(theme().accent))
        .on_click(on_click(on_act, Act::Open(Surface::PullRequest)))
}

fn changes_row(changes: &Changes, fonts: &Fonts) -> Div {
    let base =
        changes.base.as_ref().map_or_else(|| "Uncommitted".into(), |base| SharedString::from(format!("vs {base}")));
    let count = |sign: char, count: u64, color| {
        div()
            .flex_none()
            // Puts both fonts on one line.
            .pt(px(1.))
            .font_family(fonts.code.clone())
            .text_color(if count > 0 { color } else { theme().muted })
            .child(SharedString::from(format!("{sign}{}", grouped(count))))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.))
        .px(px(INSET))
        .child(icon(Icon::FileDiff, 16., theme().muted))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .ml(px(TEXT - INSET - 16.))
                .child(div().flex_none().child("Changes"))
                .child(ui::cut_off(base).flex_1().ml(px(6.)).font_weight(FontWeight::NORMAL).text_color(theme().muted))
                .child(count('+', changes.additions, theme().success).ml(px(14.)))
                .child(count('-', changes.deletions, theme().error).ml(px(8.))),
        )
}

fn status_of(chat: &ThreadShell) -> RunStatus {
    chat.activity_run_status.unwrap_or(chat.status)
}

/// Opens the side chat's tab.
fn side_chat_row(chat: &ThreadShell, on_act: &OnAct) -> Stateful<Div> {
    let idle = fade(theme().muted, 0.45);
    let (label, color) = match status_of(chat) {
        RunStatus::Preparing | RunStatus::Starting => ("Starting", idle),
        RunStatus::Running => ("Running", theme().dot_working),
        RunStatus::Queued => ("Queued", idle),
        RunStatus::Waiting => ("Waiting", theme().dot_working),
        RunStatus::Completed => ("Done", theme().dot_done),
        RunStatus::Failed => ("Failed", theme().dot_failed),
        RunStatus::Cancelled | RunStatus::Interrupted => ("Stopped", idle),
        RunStatus::RolledBack => ("Reverted", idle),
        RunStatus::Superseded => ("Superseded", idle),
        RunStatus::Idle => ("Idle", idle),
        RunStatus::Unknown => ("Unknown", idle),
    };
    div()
        .id(SharedString::from(format!("side-chat-{}", chat.id)))
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.))
        .px(px(INSET))
        .cursor_pointer()
        .hover(|style| style.bg(fade(theme().accent, 0.6)))
        .on_click(on_click(on_act, Act::OpenSideChat(chat.id.clone())))
        .child(
            div().relative().flex_none().child(icon(Icon::MessagesSquare, 16., theme().muted)).child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .size(px(8.))
                    .rounded(px(theme().circle(8.)))
                    .border_2()
                    .border_color(theme().popover)
                    .bg(color),
            ),
        )
        .child(
            ui::cut_off(ui::shared(&chat.title))
                .flex_1()
                .ml(px(TEXT - INSET - 16.))
                .mr(px(32.))
                .text_size(px(14.))
                .line_height(px(16.))
                .text_color(fade(theme().foreground, 0.85)),
        )
        .child(note(label).when(label == "Failed", |note| note.text_color(theme().dot_failed)))
}
