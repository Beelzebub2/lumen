//! Keeps the home screen widgets and the Quick Settings tile in step with Lumen: glance.rs puts what goes on in a few
//! words, Java's Widgets and ShareTile draw them.

use std::sync::Mutex;

use jni::objects::JValue;

use crate::core::Core;
use crate::glance::Glance;
use crate::jvm;

/// What Java was told last.
static TOLD: Mutex<Option<Glance>> = Mutex::new(None);

/// Tells Java when something changed. Called on every change in the core, by whatever thread made it, so it must not
/// change the core itself.
pub fn refresh(core: &Core) {
    let now = Glance::of(&crate::android::core_view(core));
    let mut told = TOLD.lock().unwrap();
    if told.as_ref() == Some(&now) {
        return;
    }
    let done = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (title, detail) = (env.new_string(&now.title)?, env.new_string(&now.detail)?);
        let (sharing, sound) = (env.new_string(&now.sharing)?, env.new_string(&now.sound_detail)?);
        let args = [
            JValue::Bool(now.live as u8),
            JValue::Int(now.viewers as i32),
            JValue::Bool(now.active as u8),
            JValue::Object(&title),
            JValue::Object(&detail),
            JValue::Object(&sharing),
            JValue::Int(now.sound as i32),
            JValue::Object(&sound),
        ];
        env.call_static_method(class, "glance", "(ZIZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;ILjava/lang/String;)V", &args)?;
        Ok(())
    });
    if done.is_some() {
        *told = Some(now);
    }
}
