use schema::{
    backend_config::BackendConfig,
    instance::{InstanceConfiguration, InstanceJvmFlagsConfiguration, InstanceWrapperCommandConfiguration},
};

pub fn apply_global_launch_defaults(instance: &mut InstanceConfiguration, global: &BackendConfig) {
    let instance_memory_enabled = instance.memory.as_ref().is_some_and(|memory| memory.enabled);
    if !instance_memory_enabled {
        if let Some(memory) = &global.memory
            && memory.enabled
        {
            instance.memory = Some(*memory);
        }
    }

    let instance_binary_enabled = instance.jvm_binary.as_ref().is_some_and(|binary| binary.enabled);
    if !instance_binary_enabled {
        if let Some(jvm_binary) = &global.jvm_binary
            && jvm_binary.enabled
        {
            instance.jvm_binary = Some(jvm_binary.clone());
        }
    }

    let instance_runtime_enabled = instance.java_runtime.as_ref().is_some_and(|java_runtime| java_runtime.enabled);
    if !instance_runtime_enabled {
        if let Some(java_runtime) = &global.java_runtime
            && java_runtime.enabled
        {
            instance.java_runtime = Some(java_runtime.clone());
        }
    }

    let global_flags = global
        .jvm_flags
        .as_ref()
        .filter(|flags| flags.enabled && !flags.flags.trim_ascii().is_empty());
    let instance_flags = instance
        .jvm_flags
        .as_ref()
        .filter(|flags| flags.enabled && !flags.flags.trim_ascii().is_empty());

    match (global_flags, instance_flags) {
        (Some(global), Some(instance_flags)) => {
            instance.jvm_flags = Some(InstanceJvmFlagsConfiguration {
                enabled: true,
                flags: format!("{} {}", global.flags, instance_flags.flags).into(),
            });
        },
        (Some(global), None) => {
            instance.jvm_flags = Some(global.clone());
        },
        _ => {},
    }

    // An instance that has its own turned on uses that instead, even if it's blank
    for (instance_hook, global_hook) in [
        (&mut instance.wrapper_command, &global.launch_hooks.wrapper),
        (&mut instance.pre_launch_hook, &global.launch_hooks.pre_launch),
        (&mut instance.post_exit_hook, &global.launch_hooks.post_exit),
    ] {
        let has_its_own = instance_hook.as_ref().is_some_and(|hook| hook.enabled);
        if !has_its_own && !global_hook.trim_ascii().is_empty() {
            *instance_hook = Some(InstanceWrapperCommandConfiguration {
                enabled: true,
                flags: global_hook.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use schema::{backend_config::LaunchHooks, loader::Loader};

    use super::*;

    fn hook(enabled: bool, command: &str) -> Option<InstanceWrapperCommandConfiguration> {
        Some(InstanceWrapperCommandConfiguration {
            enabled,
            flags: command.into(),
        })
    }

    #[test]
    fn default_hooks_apply_unless_the_instance_has_its_own() {
        let global = BackendConfig {
            launch_hooks: LaunchHooks {
                pre_launch: "default-pre".into(),
                wrapper: "default-wrapper".into(),
                post_exit: "default-post".into(),
            },
            ..Default::default()
        };
        let mut instance = InstanceConfiguration::new("1.21.1".into(), Loader::Fabric);
        instance.pre_launch_hook = hook(true, "own-pre");
        instance.wrapper_command = hook(false, "turned-off");
        instance.post_exit_hook = hook(true, "");

        apply_global_launch_defaults(&mut instance, &global);

        assert_eq!(&*instance.pre_launch_hook.unwrap().flags, "own-pre");
        assert_eq!(&*instance.wrapper_command.unwrap().flags, "default-wrapper");
        assert_eq!(&*instance.post_exit_hook.unwrap().flags, "");
    }

    #[test]
    fn no_default_hooks_leaves_the_instance_as_it_was() {
        let mut instance = InstanceConfiguration::new("1.21.1".into(), Loader::Fabric);

        apply_global_launch_defaults(&mut instance, &BackendConfig::default());

        assert!(instance.pre_launch_hook.is_none());
        assert!(instance.wrapper_command.is_none());
        assert!(instance.post_exit_hook.is_none());
    }
}
