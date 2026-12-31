//! An instance's playtime, and its worlds and servers to go straight to.
use std::{path::Path, sync::Arc, time::Duration};

use bridge::{
    horizon::{FolderRequest, FolderResponse, Instance},
    instance::InstanceStatus,
};
use gpui::{prelude::*, *};
use gpui_component::list::ListState;

use crate::{
    entity::{
        DataEntities,
        horizon::{FolderChanged, ask_folder},
    },
    pages::instance::quickplay_subpage::{PlayIn, ServersListDelegate, WorldsListDelegate, quickplay_layout},
};

pub struct HorizonQuickplaySubpage {
    data: DataEntities,
    id: String,
    home: Arc<Path>,
    worlds: Entity<ListState<WorldsListDelegate>>,
    servers: Entity<ListState<ServersListDelegate>>,
    was_playing: bool,
    _worlds_task: Task<()>,
    _servers_task: Task<()>,
    _tick: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonQuickplaySubpage {
    pub fn new(instance: &Instance, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let play_in = PlayIn::Horizon(Box::new(instance.clone()));
        let worlds = WorldsListDelegate::new(play_in.clone(), data);
        let worlds = cx.new(|cx| ListState::new(worlds, window, cx).selectable(false).searchable(true));
        let servers = ServersListDelegate::new(play_in, data);
        let servers = cx.new(|cx| ListState::new(servers, window, cx).selectable(false).searchable(true));
        let home = instance.home.clone();
        let subscriptions = vec![
            cx.observe_window_activation(window, |page, window, cx| {
                if window.is_window_active() {
                    page.load(cx);
                }
            }),
            cx.subscribe(&data.horizon, move |page, _, FolderChanged(changed), cx| {
                if *changed == home {
                    page.load(cx);
                }
            }),
        ];
        // Counts the session up, and waits for the servers that haven't answered
        let tick = cx.spawn(async move |page, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if page.update(cx, |page, cx| page.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let mut page = Self {
            data: data.clone(),
            id: instance.id.clone(),
            home: instance.home.as_path().into(),
            worlds,
            servers,
            was_playing: false,
            _worlds_task: Task::ready(()),
            _servers_task: Task::ready(()),
            _tick: tick,
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let playing = self.data.horizon.read(cx).status(&self.id) != InstanceStatus::NotRunning;
        if playing {
            cx.notify();
        }
        if !playing && self.was_playing {
            self.load(cx);
        } else if self.servers.read(cx).delegate().waiting() {
            self.load_servers(cx);
        }
        self.was_playing = playing;
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let answer = ask_folder(&self.data.backend_handle, self.home.clone(), FolderRequest::Worlds);
        let list = self.worlds.clone();
        self._worlds_task = cx.spawn(async move |_, cx| {
            let worlds = match answer.await {
                Ok(FolderResponse::Worlds(worlds)) => worlds.to_vec(),
                _ => Vec::new(),
            };
            list.update(cx, |list, cx| {
                list.delegate_mut().set_worlds(Some(worlds));
                cx.notify();
            });
        });
        self.load_servers(cx);
    }

    fn load_servers(&mut self, cx: &mut Context<Self>) {
        let answer = ask_folder(&self.data.backend_handle, self.home.clone(), FolderRequest::Servers);
        let list = self.servers.clone();
        self._servers_task = cx.spawn(async move |_, cx| {
            let servers = match answer.await {
                Ok(FolderResponse::Servers(servers)) => servers.to_vec(),
                _ => Vec::new(),
            };
            list.update(cx, |list, cx| {
                list.delegate_mut().set_servers(Some(servers));
                cx.notify();
            });
        });
    }
}

impl Render for HorizonQuickplaySubpage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.data.horizon.read(cx);
        let session = state.session_secs(&self.id);
        // Horizon adds a session to its count once the game has closed
        let total = state.instance(&self.id).map_or(0, |instance| instance.played_secs) + session;
        quickplay_layout(session, total, &self.worlds, &self.servers, cx)
    }
}
