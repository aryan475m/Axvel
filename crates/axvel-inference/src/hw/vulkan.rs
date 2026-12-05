//! Vulkan loader shared-library presence probe (pure safe Rust, no Vulkan SDK needed).

use std::env;
use std::path::PathBuf;

/// Result of probing for the host Vulkan ICD loader library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VulkanLoaderInfo {
    /// Whether a Vulkan loader shared library was found on disk.
    pub available: bool,
    /// Path to the discovered loader library when present.
    pub loader_path: Option<PathBuf>,
}

/// Probe standard OS library paths (and `PATH` / `LD_LIBRARY_PATH`) for the Vulkan loader.
#[must_use]
pub fn probe_vulkan_loader() -> VulkanLoaderInfo {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(sys_root) = env::var_os("SystemRoot") {
            dirs.push(PathBuf::from(sys_root).join("System32"));
        } else {
            dirs.push(PathBuf::from(r"C:\Windows\System32"));
        }
        if let Some(path_var) = env::var_os("PATH") {
            dirs.extend(env::split_paths(&path_var));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(ld) = env::var_os("LD_LIBRARY_PATH") {
            dirs.extend(env::split_paths(&ld));
        }
        dirs.extend([
            PathBuf::from("/usr/lib/x86_64-linux-gnu"),
            PathBuf::from("/usr/lib/aarch64-linux-gnu"),
            PathBuf::from("/usr/lib64"),
            PathBuf::from("/usr/lib"),
            PathBuf::from("/lib/x86_64-linux-gnu"),
        ]);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(dyld) = env::var_os("DYLD_LIBRARY_PATH") {
            dirs.extend(env::split_paths(&dyld));
        }
        dirs.extend([
            PathBuf::from("/usr/local/lib"),
            PathBuf::from("/opt/homebrew/lib"),
        ]);
    }

    probe_vulkan_loader_in(&dirs)
}

/// Probe an explicit list of directories for the platform's Vulkan loader shared library.
#[must_use]
pub fn probe_vulkan_loader_in(search_dirs: &[PathBuf]) -> VulkanLoaderInfo {
    let candidates = loader_filenames();
    for dir in search_dirs {
        for name in candidates {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return VulkanLoaderInfo {
                    available: true,
                    loader_path: Some(candidate),
                };
            }
        }
    }

    VulkanLoaderInfo {
        available: false,
        loader_path: None,
    }
}

const fn loader_filenames() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["vulkan-1.dll"]
    }
    #[cfg(target_os = "linux")]
    {
        &["libvulkan.so.1", "libvulkan.so"]
    }
    #[cfg(target_os = "macos")]
    {
        &["libvulkan.1.dylib", "libvulkan.dylib", "libMoltenVK.dylib"]
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        &["libvulkan.so.1"]
    }
}
