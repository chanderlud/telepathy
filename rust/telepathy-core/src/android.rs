use std::sync::OnceLock;

use jni::{
    EnvUnowned,
    errors::{Error, ThrowRuntimeExAndDefault},
    objects::JObject,
    refs::{Global, Reference},
};

static APPLICATION_CONTEXT: OnceLock<Global<JObject<'static>>> = OnceLock::new();

#[unsafe(no_mangle)]
extern "system" fn Java_com_telepathy_frontend_MainActivity_initializeAndroidContext<'local>(
    mut env: EnvUnowned<'local>,
    _activity: JObject<'local>,
    context: JObject<'local>,
) {
    env.with_env(|env| {
        if context.is_null() {
            return Err(Error::NullPtr("applicationContext"));
        }
        let vm = env.get_java_vm()?;
        let context = env.new_global_ref(context)?;
        APPLICATION_CONTEXT.get_or_init(|| {
            // MainActivity calls this before Flutter starts. The VM and global reference
            // live for the entire process, including across activity recreation.
            unsafe {
                ndk_context::initialize_android_context(
                    vm.get_raw().cast(),
                    context.as_raw().cast(),
                );
            }
            context
        });
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}
