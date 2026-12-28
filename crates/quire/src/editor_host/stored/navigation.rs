//! Navigation inside the stored-notebook window: the find palette, opening and creating pages,
//! and the notebook-scoped workspace that records where the reader has been.

use super::*;
use crate::navigation::{
    CaptureTask, CloseTab, CopyLink, DeleteFile, DeletePage, FindPage, FocusFiles, FocusReferences,
    GoBack, GoForward, MoveFile, MovePage, NewPage, NewPageHere, NextTab, OpenContextMenu,
    OpenToday, PreviousTab, RenameFile, RenamePage, RevealInFileManager, ShowDaily,
    ShowPageHistory, ShowPages, ShowTags, ShowTasks, ToggleFavorite, ToggleSidePane, WorkspaceFile,
    create_page, page_path,
    palette::{PagePalette, PaletteChoice, PaletteMode},
};
use gpui::{DismissEvent, EntityId, SharedString, Task};
use picker::Picker;
use quire_core::workspace::{BrowserView, Destination, History, Workspace};
use quire_store::index::{IndexClient, ListedPage};
use std::collections::HashSet;

#[path = "answer_views.rs"]
mod answer_views;
#[path = "chrome.rs"]
mod chrome;
#[path = "daily.rs"]
mod daily;
#[path = "file_views.rs"]
mod file_views;
#[path = "history_views.rs"]
mod history_views;
#[path = "insert_anywhere.rs"]
mod insert_anywhere;
#[path = "menu_views.rs"]
mod menu_views;
#[path = "reference_views.rs"]
mod reference_views;
#[path = "reveal.rs"]
mod reveal;
#[path = "tag_views.rs"]
mod tag_views;
#[path = "task_views.rs"]
mod task_views;
#[path = "template_views.rs"]
mod template_views;
#[path = "tool_views.rs"]
mod tool_views;
#[path = "workspace_chrome.rs"]
mod workspace_chrome;

/// A page being created, opened once its save lands.
struct Creating {
    /// The path the new page takes, when the request names one up front.
    path: Option<String>,
    _task: Task<()>,
}

pub(super) struct Navigation {
    file: WorkspaceFile,
    pub(super) workspace: Workspace,
    pub(super) history: History,
    pub(super) editors: HashMap<EntityId, Entity<NotebookWindow>>,
    watched: HashSet<EntityId>,
    pub(super) palette: Option<Entity<Picker<PagePalette>>>,
    pub(super) dialog: Option<Entity<crate::navigation::file_dialog::FileDialog>>,
    pub(super) page_history: Option<Entity<crate::navigation::page_history::PageHistory>>,
    /// The open pointer menu, from Files, the sidebar, or a tab.
    pub(super) menu: Option<menu_views::DeployedMenu>,
    /// Renamed or moved pages, until the page list shows each at its new path with its title.
    pub(super) renamed: Vec<crate::file_actions::Renamed>,
    pub(super) pages: Vec<ListedPage>,
    pub(super) catalogue: Option<Task<()>>,
    saving: Option<Task<()>>,
    /// A save of view state waiting for typing or scrolling to pause.
    remembering: Option<Task<()>>,
    saves: usize,
    creating: Option<Creating>,
    pub(super) error: Option<SharedString>,
    /// Closes the open dialog when focus leaves it.
    leaving: Option<gpui::Subscription>,
    pub(super) side: Option<SidePane>,
    /// Where the caret goes once the page just opened can show it.
    pub(super) jump: Option<reveal::PendingJump>,
    /// The page editor that took focus last, where Vim's Insert keys typed elsewhere go.
    pub(super) last_editor: Option<gpui::WeakEntity<editor::Editor>>,
    /// The answer pane beside the main page.
    pub(super) answer: answer_views::AnswerState,
    pub(super) view: Option<BrowserView>,
    pub(super) browsers: chrome::Browsers,
    pub(super) daily: daily::DailyState,
    pub(super) database: std::path::PathBuf,
    pub(super) tags: tag_views::TagViews,
    pub(super) tasks: task_views::TaskViews,
    /// Linked reference panels by page, kept for the session so each keeps its filter.
    pub(super) references: HashMap<String, Entity<crate::navigation::references::ReferencesView>>,
    /// Linked task lists by page, kept for the session so each keeps its status filter.
    pub(super) linked_tasks:
        HashMap<String, Entity<crate::navigation::linked_tasks::LinkedTasksView>>,
    /// The guide beside the Templates page, with the ID of the page it belongs to.
    pub(super) templates_guide: Option<(String, Entity<crate::templates::guide::TemplatesGuide>)>,
    /// A question a template asks while it is inserted.
    pub(super) template_prompt: Option<Entity<Picker<crate::templates::prompt::TemplatePrompt>>>,
    /// Holds focus on the window while the shown page loads, so window keys still dispatch and
    /// the page takes focus on load only if nothing moved it meanwhile.
    pub(super) loading_focus: gpui::FocusHandle,
}

/// A closing window writes view state still waiting for typing or scrolling to pause.
impl Drop for Navigation {
    fn drop(&mut self) {
        if self.remembering.take().is_some()
            && let Err(error) = self.file.save(&self.workspace)
        {
            eprintln!("{error}");
        }
    }
}

impl Navigation {
    pub(super) fn new(
        database: &std::path::Path,
        notebook: &str,
        calendar: Option<quire_core::daily::DailyCalendar>,
        loading_focus: gpui::FocusHandle,
    ) -> Self {
        let file = WorkspaceFile::beside(database, notebook);
        Self {
            workspace: file.load(),
            file,
            history: History::default(),
            editors: HashMap::new(),
            watched: HashSet::new(),
            palette: None,
            dialog: None,
            page_history: None,
            menu: None,
            renamed: Vec::new(),
            pages: Vec::new(),
            catalogue: None,
            saving: None,
            remembering: None,
            saves: 0,
            creating: None,
            error: None,
            leaving: None,
            side: None,
            jump: None,
            last_editor: None,
            answer: answer_views::AnswerState::default(),
            view: None,
            browsers: chrome::Browsers::default(),
            daily: daily::DailyState::new(calendar),
            database: database.to_owned(),
            tags: tag_views::TagViews::default(),
            tasks: task_views::TaskViews::default(),
            references: HashMap::new(),
            linked_tasks: HashMap::new(),
            templates_guide: None,
            template_prompt: None,
            loading_focus,
        }
    }

    #[cfg(test)]
    pub(super) fn saving_idle(&self) -> bool {
        self.saving.is_none() && self.remembering.is_none()
    }

    pub(super) fn title(&self, page: &str) -> Option<&str> {
        self.pages
            .iter()
            .find(|listed| listed.page.page.as_str() == Some(page))
            .map(|listed| listed.page.title.as_str())
    }
}

impl StoredWindow {
    pub(super) fn index_client(&self, cx: &App) -> Option<IndexClient> {
        self.index
            .as_ref()
            .ok()
            .map(|index| index.read(cx).client().clone())
    }

    /// Observes a page so its editor attaches once loaded, and feeds it to the index.
    pub(super) fn watch(
        &mut self,
        page: &Entity<OpenPage>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.nav.watched.insert(page.entity_id()) {
            return;
        }
        cx.observe_in(page, window, |this, _, window, cx| {
            this.attach_editor(window, cx);
            this.finish_close(window, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            page,
            window,
            |this, page, _: &crate::page_conflict::ConflictResolved, window, cx| {
                this.reopen_resolved(page, window, cx)
            },
        )
        .detach();
        if let Ok(index) = &self.index {
            index.update(cx, |index, cx| index.track(page.clone(), cx));
        }
    }

    pub(super) fn cached_editor(&self, page: &Entity<OpenPage>) -> Option<Entity<NotebookWindow>> {
        self.nav.editors.get(&page.entity_id()).cloned()
    }

    pub(super) fn cache_editor(&mut self, page: &Entity<OpenPage>, editor: Entity<NotebookWindow>) {
        self.nav.editors.insert(page.entity_id(), editor);
    }

    pub(super) fn refresh_catalogue(&mut self, cx: &mut gpui::Context<Self>) {
        self.refresh_on_disk(cx);
        let Some(client) = self.index_client(cx) else {
            return;
        };
        self.nav.catalogue = Some(cx.spawn(async move |this, cx| {
            let pages = match client.pages() {
                Ok(reply) => reply.await.map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |this, cx| {
                match pages {
                    Ok(pages) => {
                        this.nav.pages = pages;
                        this.settle_rename();
                        this.forget_missing_pages(cx);
                    }
                    Err(error) => this.nav.error = Some(
                        format!(
                            "Cannot list pages: {error}. Wait for indexing to finish, then retry."
                        )
                        .into(),
                    ),
                }
                this.nav.catalogue = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Drops saved tabs, favorites, recents, and history entries for pages that no longer
    /// exist, as the reference does when a notebook loads. Open pages always count as present.
    fn forget_missing_pages(&mut self, cx: &mut gpui::Context<Self>) {
        let mut present: HashSet<String> = self
            .nav
            .pages
            .iter()
            .map(|listed| listed.page.page.to_lossy_string())
            .collect();
        present.extend(
            self.session
                .borrow()
                .open_pages()
                .iter()
                .map(|page| page.read(cx).id().to_owned()),
        );
        let before = self.nav.workspace.clone();
        self.nav.workspace.retain_pages(|id| present.contains(id));
        let pages = &self.nav.pages;
        let workspace = &mut self.nav.workspace;
        if workspace
            .pages
            .namespace
            .as_deref()
            .is_some_and(|namespace| {
                !pages.iter().any(|listed| {
                    quire_core::workspace::in_namespace(&listed.page.title, namespace)
                })
            })
        {
            workspace.pages.namespace = None;
        }
        self.nav
            .history
            .retain(|item| item.page_id().is_none_or(|id| present.contains(id)));
        if self.nav.workspace != before {
            self.persist(cx);
        }
    }

    /// Records view state, such as a filter, list size, or reading position, and saves it once
    /// typing or scrolling pauses.
    pub(super) fn remember(
        &mut self,
        change: impl FnOnce(&mut quire_core::workspace::Workspace),
        cx: &mut gpui::Context<Self>,
    ) {
        let before = self.nav.workspace.clone();
        change(&mut self.nav.workspace);
        if self.nav.workspace == before {
            return;
        }
        self.nav.remembering = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            this.update(cx, |this, cx| {
                this.persist(cx);
            })
            .ok();
        }));
    }

    fn persist(&mut self, cx: &mut gpui::Context<Self>) {
        self.nav.remembering = None;
        let file = self.nav.file.clone();
        let workspace = self.nav.workspace.clone();
        let previous = self.nav.saving.take();
        self.nav.saves += 1;
        let save = self.nav.saves;
        self.nav.saving = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = cx
                .background_spawn(async move { file.save(&workspace) })
                .await;
            this.update(cx, |this, cx| {
                if this.nav.saves == save {
                    this.nav.saving = None;
                }
                if let Err(error) = result {
                    this.nav.error = Some(error.into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Records a navigation in history, recents, and tabs, then shows it.
    pub(super) fn visit(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.nav.history.push(destination.clone());
        self.nav.workspace.visit(destination.clone());
        self.show(&destination, window, cx);
        self.persist(cx);
    }

    pub(super) fn show(
        &mut self,
        destination: &Destination,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.remember_tag_page(cx);
        self.nav.jump = None;
        self.nav.view = match destination {
            Destination::Browser { view } => Some(*view),
            Destination::Page { .. } | Destination::Tag { .. } => None,
        };
        self.nav.tags.shown = match destination {
            Destination::Tag { tag } => Some(tag.clone()),
            _ => None,
        };
        match (self.nav.view, self.nav.tags.shown.clone()) {
            (Some(BrowserView::Tags), _) => self.show_tags(window, cx),
            (Some(BrowserView::Tasks), _) => self.show_tasks(window, cx),
            (Some(BrowserView::Ai), _) => self.show_answer_tab(window, cx),
            (Some(view), _) => self.open_browser(view, window, cx),
            (None, Some(tag)) => self.show_tag(tag, window, cx),
            (None, None) => {}
        }
        if let Some(id) = destination.page_id() {
            let page = self.session.borrow_mut().open_page(id.to_owned(), cx);
            self.watch(&page, window, cx);
            self.page = page;
            self.editor = self.cached_editor(&self.page);
            self.attach_editor(window, cx);
            match &self.editor {
                Some(editor) => window.focus(&editor.read(cx).shown_focus(cx), cx),
                None => window.focus(&self.nav.loading_focus, cx),
            }
            self.update_title(window, cx);
            self.show_references(window, cx);
        }
        cx.notify();
    }

    pub(super) fn update_title(&self, window: &mut Window, cx: &App) {
        let title = self
            .page
            .read(cx)
            .path(cx)
            .unwrap_or_else(|| "Unsaved page".into());
        window.set_window_title(&format!("{title} · Quire Native"));
    }

    pub(super) fn open_palette(
        &mut self,
        mode: PaletteMode,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.open_palette_in(mode, String::new(), window, cx)
    }

    /// Opens the palette; a page it creates goes into `folder`.
    pub(super) fn open_palette_in(
        &mut self,
        mode: PaletteMode,
        folder: String,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(client) = self.index_client(cx) else {
            self.nav.error = Some(
                "Find needs the notebook index, which did not start. Reopen the notebook to retry."
                    .into(),
            );
            cx.notify();
            return;
        };
        let this = cx.entity().downgrade();
        let into = folder.clone();
        let choose = Rc::new(move |choice, beside, window: &mut Window, cx: &mut App| {
            let this = this.clone();
            let into = into.clone();
            window.defer(cx, move |window, cx| {
                this.update(cx, |this, cx| this.choose(choice, into, beside, window, cx))
                    .ok();
            });
        });
        let commands = match mode {
            PaletteMode::Find => crate::navigation::palette::commands(&self.command_context(cx)),
            PaletteMode::Create => Vec::new(),
        };
        let palette = PagePalette::new(client, mode, choose)
            .in_folder(folder)
            .with_commands(commands);
        let picker = cx.new(|cx| Picker::uniform_list(palette, window, cx).reopenable(false, cx));
        self.on_closed(&picker, None, |nav| nav.palette = None, window, cx);
        picker.update(cx, |picker, cx| picker.focus(window, cx));
        self.nav.palette = Some(picker);
        cx.notify();
    }

    /// Returns focus to `previous`, or to the shown page when what had it is no longer on screen.
    pub(super) fn give_back(
        &self,
        previous: Option<&gpui::FocusHandle>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        match previous.filter(|previous| self.nav.loading_focus.contains(previous, window)) {
            Some(previous) => window.focus(previous, cx),
            None => self.focus_active(window, cx),
        }
    }

    /// Runs `closed` when `overlay`, shown over the window, is dismissed. Focus then returns to
    /// `previous`, or else the shown page, unless it has already moved elsewhere.
    pub(super) fn on_closed<T: gpui::Focusable + gpui::EventEmitter<DismissEvent>>(
        &self,
        overlay: &Entity<T>,
        previous: Option<gpui::FocusHandle>,
        closed: fn(&mut Navigation),
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        cx.subscribe_in(
            overlay,
            window,
            move |this, overlay, _: &DismissEvent, window, cx| {
                closed(&mut this.nav);
                let moved = window.focused(cx).is_some()
                    && !overlay.focus_handle(cx).contains_focused(window, cx);
                if !moved {
                    this.give_back(previous.as_ref(), window, cx);
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Cancels `dialog` when focus leaves its `frame`, as Zed's modals do, so keys never go to a
    /// page behind it. Switching to another window keeps it open.
    pub(super) fn close_when_left<T: 'static>(
        &mut self,
        dialog: &Entity<T>,
        frame: &gpui::FocusHandle,
        cancel: fn(&mut T, &mut gpui::Context<T>),
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let dialog = dialog.downgrade();
        self.nav.leaving = Some(cx.on_focus_out(frame, window, move |_, _, window, cx| {
            if window.is_window_active() {
                dialog.update(cx, cancel).ok();
            }
        }));
    }

    /// Focuses what the main pane shows.
    pub(super) fn focus_active(&self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let shown = match (self.nav.view, &self.nav.tags.shown) {
            (Some(BrowserView::Tags), _) => handle(&self.nav.tags.list, cx),
            (Some(BrowserView::Tasks), _) => handle(&self.nav.tasks.list, cx),
            (Some(BrowserView::Ai), _) => self.answer_tab_focus(cx),
            (Some(BrowserView::Pages | BrowserView::Daily), _) => {
                handle(&self.nav.browsers.filter, cx)
            }
            (None, Some(_)) => handle(&self.shown_tag_page(), cx),
            (None, None) => self
                .editor
                .as_ref()
                .map(|editor| editor.read(cx).shown_focus(cx)),
        };
        window.focus(shown.as_ref().unwrap_or(&self.nav.loading_focus), cx);
    }

    fn choose(
        &mut self,
        choice: PaletteChoice,
        folder: String,
        beside: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        match choice {
            PaletteChoice::Open { page, jump } => self.open_page_at(page, jump, beside, window, cx),
            PaletteChoice::Create { title } => self.create(title, folder, beside, window, cx),
            PaletteChoice::Command(command) => self.run_palette_command(command, window, cx),
        }
    }

    pub(super) fn open_page(
        &mut self,
        page: String,
        beside: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if beside {
            self.open_beside(page, window, cx);
        } else {
            self.visit(Destination::page(page), window, cx);
        }
    }

    pub(super) fn create(
        &mut self,
        title: String,
        folder: String,
        beside: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(index) = self.index_client(cx) else {
            return;
        };
        let storage = self.session.borrow().storage();
        let path = page_path(&title, &folder).ok();
        let work = create_page(storage, index, title, folder);
        self.show_created(path, work, beside, window, cx);
    }

    /// Creates the page a link names, or opens it when it was made after the link was looked up.
    pub(super) fn create_linked(
        &mut self,
        title: String,
        beside: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(index) = self.index_client(cx) else {
            return;
        };
        let storage = self.session.borrow().storage();
        let path = page_path(&title, "").ok();
        let work = async move {
            let created = create_page(storage, index.clone(), title.clone(), String::new()).await;
            match created {
                Ok(page) => Ok(page),
                Err(error) => match crate::query_index::ask(index.find_page(title)).await {
                    Ok(Some(found)) => Ok(found.page.to_lossy_string()),
                    _ => Err(error),
                },
            }
        };
        self.show_created(path, work, beside, window, cx);
    }

    /// Opens the page `work` creates at `path`. A create of the same page already running opens it, so
    /// asking again meanwhile, as a second click on a link does, leaves it to that.
    fn show_created(
        &mut self,
        path: Option<String>,
        work: impl Future<Output = Result<String, String>> + 'static,
        beside: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if path.as_deref().is_some_and(|path| self.creating_at(path)) {
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.nav.creating = None;
                match result {
                    Ok(page) => {
                        this.nav.error = None;
                        this.open_page(page, beside, window, cx);
                        this.refresh_catalogue(cx);
                    }
                    Err(error) => this.nav.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        self.nav.creating = Some(Creating { path, _task: task });
    }

    /// Whether a create of the page at `path` is still saving.
    pub(super) fn creating_at(&self, path: &str) -> bool {
        self.nav
            .creating
            .as_ref()
            .is_some_and(|creating| creating.path.as_deref() == Some(path))
    }

    pub(super) fn register_navigation(div: gpui::Div, cx: &mut gpui::Context<Self>) -> gpui::Div {
        div.key_context(crate::navigation::NAVIGATION_CONTEXT)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.insert_anywhere(event, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FindPage, window, cx| {
                this.open_palette(PaletteMode::Find, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewPage, window, cx| {
                this.open_palette(PaletteMode::Create, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go(true, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go(false, window, cx)))
            .on_mouse_up(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go(true, window, cx)),
            )
            .on_mouse_up(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(active) = this.nav.workspace.active.clone() {
                    this.close_tabs(|tab| tab == &active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.cycle_tab(-1, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleSidePane, window, cx| this.toggle_side(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleFavorite, _, cx| this.toggle_favorite(cx)))
            .on_action(cx.listener(|this, _: &ShowPages, window, cx| {
                this.visit(
                    Destination::Browser {
                        view: BrowserView::Pages,
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ShowDaily, window, cx| {
                this.visit(
                    Destination::Browser {
                        view: BrowserView::Daily,
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ShowTags, window, cx| {
                this.visit(
                    Destination::Browser {
                        view: BrowserView::Tags,
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ShowTasks, window, cx| {
                this.visit(
                    Destination::Browser {
                        view: BrowserView::Tasks,
                    },
                    window,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &CaptureTask, window, cx| this.capture_task(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusReferences, window, cx| {
                this.focus_references(window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusFiles, window, cx| this.focus_files(window, cx)))
            .on_action(cx.listener(
                |this, _: &crate::navigation::FocusTemplatesGuide, window, cx| {
                    this.focus_templates_guide(window, cx)
                },
            ))
            .on_action(cx.listener(|this, _: &OpenToday, window, cx| this.open_today(window, cx)))
            .on_action(
                cx.listener(|this, _: &DeletePage, window, cx| this.delete_shown_page(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DeleteFile, window, cx| {
                    this.delete_selected_file(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &RenamePage, window, cx| this.rename_shown_page(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &RenameFile, window, cx| {
                    this.rename_selected_file(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &MovePage, window, cx| this.move_shown_page(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowPageHistory, window, cx| this.show_history(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveFile, window, cx| this.move_selected_file(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenContextMenu, window, cx| {
                this.deploy_active_tab_menu(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyLink, _, cx| {
                if let Some(page) = this.shown_page(cx) {
                    this.copy_link(&page, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &RevealInFileManager, _, cx| {
                if let Some(page) = this.shown_page(cx) {
                    this.reveal_page(&page, cx)
                }
            }))
    }

    /// Moves through history without recording recents, restoring a closed tab if needed.
    pub(super) fn go(&mut self, back: bool, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.nav.palette.is_some() {
            return;
        }
        let destination = if back {
            self.nav.history.back()
        } else {
            self.nav.history.forward()
        };
        if let Some(destination) = destination {
            self.nav.workspace.show(destination.clone());
            self.show(&destination, window, cx);
            self.persist(cx);
        }
    }

    pub(super) fn close_tabs(
        &mut self,
        closing: impl Fn(&Destination) -> bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.close_tabs_preferring(closing, None, window, cx)
    }

    /// Closes tabs, showing `preferred` when the active tab closed and `preferred` stays open.
    pub(super) fn close_tabs_preferring(
        &mut self,
        closing: impl Fn(&Destination) -> bool,
        preferred: Option<&Destination>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(next) = self.nav.workspace.close(closing, preferred) {
            self.nav.history.push(next.clone());
            self.show(&next, window, cx);
        }
        self.persist(cx);
        cx.notify();
    }

    fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let tabs = &self.nav.workspace.tabs;
        if tabs.is_empty() {
            return;
        }
        let current = self
            .nav
            .workspace
            .active
            .as_ref()
            .and_then(|active| tabs.iter().position(|tab| tab == active))
            .unwrap_or(0) as isize;
        let next = (current + step).rem_euclid(tabs.len() as isize) as usize;
        let destination = tabs[next].clone();
        self.visit(destination, window, cx);
    }

    fn toggle_side(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.nav.side.is_some() {
            self.close_side(window, cx);
        } else if self.nav.view.is_none() && self.nav.tags.shown.is_none() {
            let id = self.page.read(cx).id().to_owned();
            self.open_beside(id, window, cx);
        }
    }

    pub(super) fn toggle_favorite(&mut self, cx: &mut gpui::Context<Self>) {
        if let Some(active) = self.nav.workspace.active.clone() {
            self.nav.workspace.toggle_favorite(active);
            self.persist(cx);
            cx.notify();
        }
    }
}

/// The second pane beside the main page. Holds a page only, as in the reference.
pub(super) struct SidePane {
    pub(super) page: Entity<OpenPage>,
    pub(super) editor: Option<Entity<NotebookWindow>>,
    focus: bool,
}

impl StoredWindow {
    pub(super) fn open_beside(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.place_beside(id, true, window, cx);
    }

    /// Opens a page in the side pane; `focus` moves the caret there once it loads, which a
    /// restored pane at startup must not do.
    pub(super) fn place_beside(
        &mut self,
        id: String,
        focus: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.nav.jump = None;
        let page = self.session.borrow_mut().open_page(id.clone(), cx);
        self.watch(&page, window, cx);
        self.nav.side = Some(SidePane {
            page,
            editor: None,
            focus,
        });
        self.nav.workspace.side = Some(id);
        self.attach_side(window, cx);
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn close_side(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.nav.side = None;
        self.nav.workspace.side = None;
        self.focus_active(window, cx);
        self.persist(cx);
        cx.notify();
    }

    /// Builds the side pane's own editor once its page loads. Two views of one page keep one
    /// shared buffer, so edits on either side reach the same persistence stream.
    pub(super) fn attach_side(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(side) = &self.nav.side else {
            return;
        };
        if side.editor.is_some() {
            return;
        }
        let page = side.page.clone();
        let Some(analysis) = page.read(cx).loaded().map(|loaded| loaded.analysis.clone()) else {
            return;
        };
        let writes = page.read(cx).persistence().is_some();
        let focus = side.focus;
        let previous = window.focused(cx);
        let editor = cx.new(|cx| NotebookWindow::for_notebook_page(analysis, writes, window, cx));
        self.link_editors(&editor, window, cx);
        self.track_editor_focus(&editor, window, cx);
        match (focus, previous) {
            (true, _) => window.focus(&editor.read(cx).shown_focus(cx), cx),
            (false, Some(previous)) => window.focus(&previous, cx),
            (false, None) => window.blur(cx),
        }
        self.attach_page_info(&page, cx);
        Self::invite_writing(&editor, window, cx);
        self.keep_reading_position(&editor, &page, true, window, cx);
        if let Some(side) = &mut self.nav.side {
            side.editor = Some(editor);
        }
        self.show_side_references(window, cx);
        self.apply_jump(window, cx);
    }
}

fn handle<T: gpui::Focusable>(view: &Option<Entity<T>>, cx: &App) -> Option<gpui::FocusHandle> {
    view.as_ref().map(|view| view.focus_handle(cx))
}

pub(super) fn holds_focus(editor: &Entity<NotebookWindow>, window: &Window, cx: &App) -> bool {
    editor.read(cx).focused_pane(window, cx).is_some()
}

impl StoredWindow {
    /// Saves the page whose editor holds focus, so Command-S in the side pane saves that page.
    pub(super) fn save_focused(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let side = self.nav.side.as_ref().filter(|side| {
            side.editor
                .as_ref()
                .is_some_and(|editor| holds_focus(editor, window, cx))
        });
        match side.and_then(|side| side.page.read(cx).persistence().cloned()) {
            Some(persistence) => {
                persistence.update(cx, |page, cx| page.save(cx));
                self.close_error = None;
            }
            None => self.save_page(cx),
        }
    }

    /// The panes under the tab strip: the main pane, then the AI answer, the side pane, Help,
    /// and README.md beside it. A page pane has its toolbar above and its status bar below.
    pub(super) fn render_body(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let shown = self
            .tag_content()
            .or(self.task_content())
            .or(self.answer_tab_content());
        let mut page_editor = None;
        let content = match (self.nav.view, shown) {
            (Some(BrowserView::Tags | BrowserView::Tasks | BrowserView::Ai), Some(view))
            | (None, Some(view)) => view,
            (Some(view), _) => self.render_browser(view, window, cx).into_any_element(),
            (None, None) => match self.editor.clone() {
                Some(editor) => {
                    page_editor = Some(editor.clone());
                    gpui::div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            gpui::div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(self.render_page_header(&self.page, cx))
                                .child(
                                    gpui::div()
                                        .flex_1()
                                        .min_h_0()
                                        .pl(super::page_views::EDITOR_INSET)
                                        .child(editor),
                                ),
                        )
                        .children(self.render_details(cx))
                        .into_any_element()
                }
                None => gpui::div().into_any_element(),
            },
        };
        let main = gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(page_editor.as_ref(), |main, editor| {
                main.child(self.render_page_toolbar(editor, cx))
            })
            .child(match self.shown_templates_guide(cx) {
                Some(guide) => gpui::div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(content),
                    )
                    .child(guide)
                    .into_any_element(),
                None => content,
            })
            .when_some(self.shown_linked_tasks(cx), |main, tasks| {
                let listing = tasks.read(cx).lists_tasks();
                main.child(tasks)
                    .when(!listing, |main| main.children(self.shown_references(cx)))
            })
            .when_some(page_editor.as_ref(), |main, editor| {
                main.child(self.render_status_bar(&self.page, editor, cx))
            });
        let side = self
            .nav
            .side
            .as_ref()
            .and_then(|side| Some((side.page.clone(), side.editor.clone()?)))
            .map(|(page, editor)| {
                (
                    self.render_side_toolbar(&page, &editor, cx),
                    self.render_page_header(&page, cx),
                    self.render_status_bar(&page, &editor, cx),
                    editor,
                    self.render_side_details(&page, cx),
                )
            });
        let showcase = self.showcase_pane(cx);
        let answer = self.nav.answer.pane.clone();
        let help = self.help_pane(cx);
        gpui::div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(main)
            .when_some(answer, |div, pane| {
                div.child(
                    gpui::div()
                        .w(gpui::px(420.))
                        .flex_none()
                        .min_h_0()
                        .border_l_1()
                        .border_color(cx.theme().colors().border)
                        .child(pane),
                )
            })
            .when_some(side, |div, (tools, header, status, editor, details)| {
                div.child(
                    gpui::div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .border_l_1()
                        .border_color(cx.theme().colors().border)
                        .child(tools)
                        .child(
                            gpui::div()
                                .flex()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    gpui::div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(header)
                                        .child(
                                            gpui::div()
                                                .flex_1()
                                                .min_h_0()
                                                .pl(super::page_views::EDITOR_INSET)
                                                .child(editor),
                                        ),
                                )
                                .children(details),
                        )
                        .children(self.render_side_references(cx))
                        .child(status),
                )
            })
            .when_some(help, |div, pane| div.child(pane))
            .when_some(showcase, |div, pane| div.child(pane))
    }
}

#[cfg(test)]
#[path = "navigation_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod workspace_tests;

#[cfg(test)]
#[path = "daily_tests.rs"]
mod daily_tests;

#[cfg(test)]
#[path = "tags_tests.rs"]
mod tags_tests;

#[cfg(test)]
#[path = "references_tests.rs"]
mod references_tests;

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tasks_tests;

#[cfg(test)]
#[path = "links_tests.rs"]
mod links_tests;

#[cfg(test)]
#[path = "completion_tests.rs"]
mod completion_tests;

#[cfg(test)]
#[path = "rendered_links_tests.rs"]
mod rendered_links_tests;

#[cfg(test)]
#[path = "embeds_tests.rs"]
mod embeds_tests;

#[cfg(test)]
#[path = "file_tests.rs"]
mod file_tests;

#[cfg(test)]
#[path = "exchange_tests.rs"]
mod exchange_tests;

#[cfg(test)]
#[path = "document_export_tests.rs"]
mod document_export_tests;

#[cfg(test)]
#[path = "roam_tests.rs"]
mod roam_tests;

#[cfg(test)]
#[path = "move_tests.rs"]
mod move_tests;

#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;

#[cfg(test)]
#[path = "task_lists_tests.rs"]
mod task_lists_tests;

#[cfg(test)]
#[path = "folder_tests.rs"]
mod folder_tests;

#[cfg(test)]
#[path = "template_tests.rs"]
mod template_tests;

#[cfg(test)]
#[path = "template_insert_tests.rs"]
mod template_insert_tests;

#[cfg(test)]
#[path = "media_tests.rs"]
mod media_tests;

#[cfg(test)]
#[path = "media_pdf_tests.rs"]
mod media_pdf_tests;

#[cfg(test)]
#[path = "media_attach_tests.rs"]
mod media_attach_tests;

#[cfg(test)]
#[path = "media_folder_tests.rs"]
mod media_folder_tests;

#[cfg(test)]
#[path = "menu_tests.rs"]
mod menu_tests;

#[cfg(test)]
#[path = "page_menu_tests.rs"]
mod page_menu_tests;

#[cfg(test)]
#[path = "backups_tests.rs"]
mod backups_tests;

#[cfg(test)]
#[path = "sync_tests.rs"]
mod sync_tests;

#[cfg(test)]
#[path = "answer_tests.rs"]
mod answer_tests;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "data_tests.rs"]
mod data_tests;

#[cfg(test)]
#[path = "block_move_tests.rs"]
mod block_move_tests;

#[cfg(test)]
#[path = "fresh_ids_tests.rs"]
mod fresh_ids_tests;

#[cfg(test)]
#[path = "zoom_tests.rs"]
mod zoom_tests;

#[cfg(test)]
#[path = "fold_tests.rs"]
mod fold_tests;

#[cfg(test)]
#[path = "live_tests.rs"]
mod live_tests;

#[cfg(test)]
#[path = "page_views_tests.rs"]
mod page_views_tests;

#[cfg(test)]
#[path = "example_tests.rs"]
mod example_tests;

#[cfg(test)]
#[path = "workspace_chrome_tests.rs"]
mod workspace_chrome_tests;

#[cfg(test)]
#[path = "key_tests.rs"]
mod key_tests;

#[cfg(test)]
#[path = "cost_law_tests.rs"]
mod cost_law_tests;
#[cfg(test)]
#[path = "view_law_tests.rs"]
mod view_law_tests;
