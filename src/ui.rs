use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use alhazen_core::audio::AudioOutputConfig;
use alhazen_core::{Player, PlayerEvent, PlayerState, VideoFrame};
use iced::widget::{button, column, container, image, row, slider, text, text_input};
use iced::{ContentFit, Element, Fill, Subscription, Task, Theme};

use crate::{Result, playback::Input};

pub fn run(input: Option<Input>) -> Result<()> {
    let has_wayland = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if !has_wayland {
        return Err("A Wayland session is required to open the player window.".into());
    }
    iced::application(move || App::boot(input.clone()), App::update, App::view)
        .title("Focus Tube · Playback prototype")
        .theme(Theme::Dark)
        .window_size((960.0, 660.0))
        .subscription(App::subscription)
        .run()?;
    Ok(())
}

#[derive(Clone)]
enum Message {
    PathChanged(String),
    Open,
    Opened(std::result::Result<Arc<Player>, String>),
    Tick,
    PlayPause,
    Speed(f32),
    SeekPreview(f32),
    Seek,
}

struct App {
    path: String,
    player: Option<Arc<Player>>,
    loading: bool,
    notice: Option<String>,
    frame: Option<(Duration, image::Handle)>,
    seeking: Option<f32>,
}

impl App {
    fn boot(input: Option<Input>) -> (Self, Task<Message>) {
        let mut app = Self {
            path: String::new(),
            player: None,
            loading: false,
            notice: None,
            frame: None,
            seeking: None,
        };
        let task = input.map_or_else(Task::none, |input| app.open(input));
        (app, task)
    }

    fn open(&mut self, input: Input) -> Task<Message> {
        self.loading = true;
        self.notice = None;
        if let Some(player) = &self.player {
            player.pause();
        }
        Task::perform(
            async move {
                input
                    .open(AudioOutputConfig::Default)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            },
            Message::Opened,
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        if self.player.is_some() {
            iced::time::every(Duration::from_millis(16)).map(|_| Message::Tick)
        } else {
            Subscription::none()
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::PathChanged(path) => self.path = path,
            Message::Open if !self.loading && !self.path.trim().is_empty() => {
                return self.open(Input::File(PathBuf::from(self.path.trim())));
            }
            Message::Open => {}
            Message::Opened(result) => {
                self.loading = false;
                match result {
                    Ok(player) => {
                        self.player = Some(player);
                        self.frame = None;
                        self.seeking = None;
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::Tick => self.refresh_frame(),
            Message::PlayPause => {
                if let Some(player) = &self.player {
                    if matches!(
                        player.state(),
                        PlayerState::Playing | PlayerState::Buffering
                    ) {
                        player.pause();
                    } else {
                        if matches!(player.state(), PlayerState::Ended) && player.is_seekable() {
                            player.seek(Duration::ZERO);
                        }
                        player.play();
                    }
                }
            }
            Message::Speed(speed) => {
                if let Some(player) = &self.player {
                    player.set_speed(f64::from(speed));
                }
            }
            Message::SeekPreview(time) => self.seeking = Some(time),
            Message::Seek => {
                if let (Some(seconds), Some(player)) = (self.seeking.take(), &self.player) {
                    player.seek(Duration::from_secs_f32(seconds));
                    self.frame = None;
                }
            }
        }
        Task::none()
    }

    fn refresh_frame(&mut self) {
        let Some(player) = &self.player else { return };
        for event in player.events().try_iter() {
            match event {
                PlayerEvent::Error(error) => self.notice = Some(error.to_string()),
                PlayerEvent::Warning(warning) => self.notice = Some(warning),
                _ => {}
            }
        }
        if let Some(VideoFrame::Bgra {
            width,
            height,
            bgra,
            pts,
        }) = player.current_frame()
            && self.frame.as_ref().is_none_or(|(shown, _)| *shown != pts)
        {
            let mut rgba = bgra.to_vec();
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            self.frame = Some((pts, image::Handle::from_rgba(width, height, rgba)));
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let open = row![
            text_input("Path to a local media file", &self.path)
                .on_input(Message::PathChanged)
                .on_submit(Message::Open)
                .padding(9),
            button("Open").padding(9).on_press_maybe(
                (!self.loading && !self.path.trim().is_empty()).then_some(Message::Open),
            ),
        ]
        .spacing(8);
        let picture: Element<'_, Message> = match &self.frame {
            Some((_, frame)) => image(frame.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Contain)
                .into(),
            None => container(text(if self.loading {
                "Opening media…"
            } else {
                "Open a local video to test playback"
            }))
            .center_x(Fill)
            .center_y(Fill)
            .into(),
        };
        let mut layout = column![open, container(picture).width(Fill).height(Fill)]
            .spacing(12)
            .padding(14);
        if let Some(player) = &self.player {
            let elapsed = self
                .seeking
                .unwrap_or_else(|| player.position().as_secs_f32());
            if let Some(duration) = player.duration().filter(|duration| !duration.is_zero())
                && player.is_seekable()
            {
                layout = layout.push(
                    slider(0.0..=duration.as_secs_f32(), elapsed, Message::SeekPreview)
                        .step(0.1_f32)
                        .on_release(Message::Seek),
                );
            }
            let caption = if matches!(
                player.state(),
                PlayerState::Playing | PlayerState::Buffering
            ) {
                "Pause"
            } else {
                "Play"
            };
            layout = layout.push(
                row![
                    button(caption)
                        .padding(8)
                        .on_press_maybe((!self.loading).then_some(Message::PlayPause)),
                    text(format!(
                        "{} / {}",
                        timestamp(elapsed),
                        player
                            .duration()
                            .map_or_else(|| "—".to_owned(), |d| timestamp(d.as_secs_f32()))
                    )),
                    slider(0.5..=4.0, player.speed() as f32, Message::Speed)
                        .step(0.25_f32)
                        .width(160),
                    text(format!("{:.2}×", player.speed())),
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            );
        }
        if let Some(notice) = &self.notice {
            layout = layout.push(text(notice));
        }
        layout.into()
    }
}

fn timestamp(seconds: f32) -> String {
    let whole_seconds = seconds as u64;
    format!("{}:{:02}", whole_seconds / 60, whole_seconds % 60)
}
