use std::{
    collections::{HashMap, VecDeque},
    env,
    sync::Arc,
};

use serenity::{
    Client,
    all::{
        ChannelId, Context, EventHandler, GatewayIntents, GuildId, Http, model::channel::Message,
    },
    async_trait,
    futures::lock::Mutex,
};
use songbird::{
    Event::Track,
    SerenityInit,
    input::{Compose, YoutubeDl},
};
use songbird::{
    Songbird,
    events::{Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent},
};

type GuildQueues = Arc<Mutex<HashMap<GuildId, VecDeque<String>>>>;
struct Handler {
    guild_queues: GuildQueues,
}
struct NextTrackHandler {
    guild_id: GuildId,
    channel_id: ChannelId,
    http: Arc<Http>,
    manager: Arc<Songbird>,
    queues: GuildQueues,
}

#[async_trait]
impl VoiceEventHandler for NextTrackHandler {
    async fn act(&self, _ctx: &EventContext<'_>) -> Option<Event> {
        Handler::play_next(
            self.guild_id,
            self.channel_id,
            self.http.clone(),
            self.manager.clone(),
            self.queues.clone(),
        )
        .await;
        None
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn message(&self, ctx: Context, msg: Message) {
        if msg.author.bot {
            return;
        }
        if msg.content.starts_with("!play ") {
            self.play(&ctx, &msg).await;
        } else if msg.content == "!skip" {
            self.skip(&ctx, &msg).await;
        } else if msg.content == "!stop" {
            self.stop(&ctx, &msg).await;
        }
    }
}
impl Handler {
    pub async fn play(&self, ctx: &Context, msg: &Message) {
        let Some(guild_id) = msg.guild_id else {
            return;
        };
        if msg.author.bot {
            return;
        }
        let song_name = msg
            .content
            .strip_prefix("!play ")
            .unwrap_or(" ")
            .trim()
            .to_string();
        if song_name.is_empty() {
            let _ = msg
                .reply(&ctx.http, "Please add a song name or a link")
                .await;
            return;
        }
        let channel_id = {
            let Some(guild) = msg.guild(&ctx.cache) else {
                return;
            };
            guild
                .voice_states
                .get(&msg.author.id)
                .and_then(|v| v.channel_id)
        };
        let Some(connect_to) = channel_id else {
            let _ = msg.reply(&ctx.http, "join a voice channel first").await;
            return;
        };
        let manager = songbird::get(&ctx)
            .await
            .expect("Songbird is still in initialisation state");
        let Ok(handler_lock) = manager.join(guild_id, connect_to).await else {
            let _ = msg
                .reply(&ctx.http, "Error joining the voice channel")
                .await;
            return;
        };
        let is_idle = {
            let mut map = self.guild_queues.lock().await;
            map.entry(guild_id)
                .or_default()
                .push_back(song_name.clone());
            let handler = handler_lock.lock().await;
            handler.queue().is_empty()
        };

        if is_idle {
            let _ = msg
                .reply(&ctx.http, format!("Playing: **{song_name}**"))
                .await;
            Self::play_next(
                guild_id,
                msg.channel_id,
                ctx.http.clone(),
                manager,
                self.guild_queues.clone(),
            )
            .await;
        } else {
            let _ = msg
                .reply(&ctx.http, format!("Added to queue: **{song_name}**"))
                .await;
        }
    }

    pub async fn play_next(
        guild_id: GuildId,
        channel_id: ChannelId,
        http: Arc<Http>,
        manager: Arc<Songbird>,
        queues: GuildQueues,
    ) {
        let Some(handler_lock) = manager.get(guild_id) else {
            return;
        };

        {
            let handler = handler_lock.lock().await;
            if !handler.queue().is_empty() {
                return;
            }
        }

        let next_song = {
            let mut map = queues.lock().await;
            map.get_mut(&guild_id).and_then(|v| v.pop_front())
        };

        let Some(song_name) = next_song else {
            return;
        };

        let http_client = reqwest::Client::new();
        let mut source = if song_name.starts_with("http://") || song_name.starts_with("https://") {
            YoutubeDl::new(http_client.clone(), song_name)
        } else {
            YoutubeDl::new_search(http_client.clone(), song_name)
        };
        if let Ok(meta) = source.aux_metadata().await {
            let title = meta.title.as_deref().unwrap_or("Unknown Title");
            let url = meta.source_url.as_deref().unwrap_or("");
            let _ = channel_id
                .say(&http, format!("Now playing: **{title}**\n{url}"))
                .await;
        }
        let mut handler = handler_lock.lock().await;
        let track_handle = handler.enqueue_input(source.into()).await;
        let _ = track_handle.add_event(
            Track(TrackEvent::End),
            NextTrackHandler {
                guild_id,
                channel_id,
                http,
                manager: manager.clone(),
                queues: queues.clone(),
            },
        );
    }

    pub async fn skip(&self, ctx: &Context, msg: &Message) {
        let Some(guild_id) = msg.guild_id else {
            return;
        };
        let manager = songbird::get(ctx).await.expect("songbird not initialised");
        if let Some(handler_lock) = manager.get(guild_id) {
            let handler = handler_lock.lock().await;
            let queue = handler.queue();
            let _ = queue.skip();
            let _ = msg
                .channel_id
                .say(&ctx.http, "The song has been stopped")
                .await;
        } else {
            let _ = msg.channel_id.say(&ctx.http, "Not in voice channel").await;
        }
    }

    pub async fn stop(&self, ctx: &Context, msg: &Message) {
        let Some(guild_id) = msg.guild_id else {
            return;
        };
        let manager = songbird::get(ctx).await.expect("songbird not initialised");

        if let Some(handler_lock) = manager.get(guild_id) {
            let handler = handler_lock.lock().await;
            let queue = handler.queue();
            queue.stop();
            const CONTENT: &'static str = "The song has been stopped";
            let _ = msg.channel_id.say(&ctx.http, CONTENT).await;
        } else {
            const CONTENT: &'static str = "Not in voice channel";
            let _ = msg.channel_id.say(&ctx.http, CONTENT).await;
        }
    }
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    let token = env::var("DISCORD_TOKEN").expect("Expected token for discord is not found");
    let intents = GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT
        | GatewayIntents::GUILD_VOICE_STATES
        | GatewayIntents::GUILDS;
    let handler = Handler {
        guild_queues: Arc::new(Mutex::new(HashMap::new())),
    };
    let mut client = Client::builder(&token, intents)
        .event_handler(handler)
        .register_songbird()
        .await
        .expect("Error creating client");
    if let Err(why) = client.start().await {
        println!("Client error : {:?}", why);
    }
}
