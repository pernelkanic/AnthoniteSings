use std::env;

use serenity::{
    Client,
    all::{Context, EventHandler, GatewayIntents, model::channel::Message},
    async_trait,
};
use songbird::events::{Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent};
use songbird::{
    SerenityInit,
    input::{Compose, YoutubeDl},
};
struct Handler;

struct TrackErrorNotifier;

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
        let http_client = reqwest::Client::new();
        let song_name = msg
            .content
            .strip_prefix("!play")
            .unwrap_or("")
            .trim()
            .to_string();
        if song_name.is_empty() {
            let _ = msg
                .channel_id
                .say(&ctx.http, "Please provide a song name or link!")
                .await;
            return;
        }
        let (source, reply_text) =
            if song_name.starts_with("http://") || song_name.starts_with("https://") {
                let mut yt = YoutubeDl::new(http_client, song_name);
                let reply = match yt.aux_metadata().await {
                    Ok(meta) => {
                        let title = meta.title.unwrap_or_else(|| "Unknown Title".to_string());
                        let url = meta.source_url.unwrap_or_default();
                        format!("Added **[{}]({})** to queue!", title, url)
                    }
                    Err(_) => "Added song to queue!".to_string(),
                };
                (yt, reply)
            } else {
                let mut search_req = YoutubeDl::new_search(http_client.clone(), song_name);
                let first_result = search_req
                    .search(Some(1))
                    .await
                    .ok()
                    .and_then(|mut results| results.next());

                if let Some(meta) = first_result {
                    let title = meta.title.unwrap_or_else(|| "Unknown Title".to_string());
                    let url = meta.source_url.unwrap_or_default();
                    let reply = format!("Added **[{}]({})** to queue!", title, url);

                    (YoutubeDl::new(http_client, url), reply)
                } else {
                    let _ = msg.reply(&ctx.http, "No matching songs found!").await;
                    return;
                }
            };

        {
            let mut handler = handler_lock.lock().await;
            handler.add_global_event(TrackEvent::Error.into(), TrackErrorNotifier);
            handler.enqueue_input(source.into()).await;
        }

        let _ = msg.reply(&ctx.http, reply_text).await;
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
