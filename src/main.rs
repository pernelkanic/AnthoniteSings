use std::{
    collections::{HashMap, VecDeque},
    env,
    sync::Arc,
};

use serenity::{
    Client,
    all::{Context, EventHandler, GatewayIntents, GuildId, model::channel::Message},
    async_trait,
    futures::lock::Mutex,
};
use songbird::{
    SerenityInit,
    input::{Compose, YoutubeDl},
};
use songbird::{
    Songbird,
    events::{Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent},
};

type GuildQueues = Arc<Mutex<HashMap<GuildId, VecDeque<String>>>>;
struct Handler {
    guildQueues: GuildQueues,
}
struct NextTrackHandler {
    guildId: GuildId,
    manager: Arc<Songbird>,
    queues: GuildQueues,
}
struct TrackErrorNotifier;

#[async_trait]
impl VoiceEventHandler for NextTrackHandler {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        play_next(self.guildId, self.manager.clone(), self.queues.clone()).await;
        None;
    }
}
#[async_trait]
impl VoiceEventHandler for TrackErrorNotifier {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(track_list) = ctx {
            for (state, handle) in *track_list {
                println!("Track {:?} error: {:?}", handle.uuid(), state.playing);
            }
        }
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

        let channel_id = {
            let Some(guild) = msg.guild(&ctx.cache) else {
                return;
            };
            guild
                .voice_states
                .get(&msg.author.id)
                .and_then(|vs| vs.channel_id)
        };
        let Some(connect_to) = channel_id else {
            let _ = msg.reply(&ctx.http, "Join a voice channel first").await;
            return;
        };
        let manager = songbird::get(ctx).await.expect("songbird not initialised");

        let Ok(handler_lock) = manager.join(guild_id, connect_to).await else {
            let _ = msg
                .reply(&ctx.http, "Error joining the voice channel.")
                .await;
            return;
        };
    }
    async fn play_next(guild_id: GuildId, manager: Arc<Songbird>, queues: GuildQueues) {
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
        let source = if song_name.starts_with("http://") || song_name.starts_with("https://") {
            YoutubeDl::new(http_client, song_name)
        } else {
            YoutubeDl::new_search(http_client, song_name)
        };

        let mut handler = handler_lock.lock().await;
        handler.enqueue_input(source.into()).await;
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
            let _ = msg
                .channel_id
                .say(&ctx.http, "The song has been stopped")
                .await;
        } else {
            let _ = msg.channel_id.say(&ctx.http, "Not in voice channel").await;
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
    let mut client = Client::builder(&token, intents)
        .event_handler(Handler)
        .register_songbird()
        .await
        .expect("Error creating client");
    if let Err(why) = client.start().await {
        println!("Client error : {:?}", why);
    }
}
