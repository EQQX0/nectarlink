// SPDX-License-Identifier: GPL-3.0-or-later
//! What one app plays, as 16 kHz mono 16-bit PCM (WASAPI process loopback,
//! Windows 10 2004 and later), and the apps there are to pick from.

#![allow(unsafe_code)]

use std::{
    collections::HashMap,
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::CloseHandle,
        Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
            AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync, AudioSessionStateExpired,
            DEVICE_STATE_ACTIVE, IActivateAudioInterfaceAsyncOperation,
            IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
            IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionManager2,
            IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVE_FORMAT_PCM, WAVEFORMATEX, eRender,
        },
        System::{
            Com::{
                BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
                StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0},
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
            Variant::VT_BLOB,
        },
    },
    core::{IUnknown, Interface, Ref, implement},
};

use crate::share_audio::App;

/// Runs `f` on a thread of its own with COM set up there.
fn with_com<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: COM for this thread only, undone below.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let result = f();
                if com {
                    // SAFETY: balances the CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
                result
            })
            .join()
            .ok()
    })
}

/// The processes with a sound session on any output.
fn playing() -> windows::core::Result<Vec<u32>> {
    let mut pids = Vec::new();
    // SAFETY: plain COM calls on this thread's objects.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 = devices.Item(d)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                // S_OK means it's Windows' own sounds.
                if session.IsSystemSoundsSession().0 == 0
                    || session.GetState().is_ok_and(|s| s == AudioSessionStateExpired)
                {
                    continue;
                }
                if let Ok(pid) = session.GetProcessId()
                    && pid != 0
                {
                    pids.push(pid);
                }
            }
        }
    }
    Ok(pids)
}

/// Every process: its parent and its executable's name.
fn processes() -> HashMap<u32, (u32, String)> {
    let mut all = HashMap::new();
    // SAFETY: a process snapshot, walked and closed here.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
            all.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    all
}

/// The first process of the program `pid` belongs to: a browser plays from a
/// child of the one that started it.
fn root(all: &HashMap<u32, (u32, String)>, mut pid: u32) -> u32 {
    // Bounded: reused process IDs can make a loop of parents.
    for _ in 0..16 {
        let Some((parent, name)) = all.get(&pid) else { break };
        if all.get(parent).is_none_or(|(_, n)| n != name) {
            break;
        }
        pid = *parent;
    }
    pid
}

/// What an app calls itself, else its file's name.
fn title(pid: u32, file: &str) -> String {
    // SAFETY: a query-only handle, closed here.
    let path = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().and_then(|process| {
            let path = super::player_window::image_path(process);
            let _ = CloseHandle(process);
            path
        })
    };
    path.and_then(|p| super::clipboard::exe_version_string(&p))
        .unwrap_or_else(|| file.trim_end_matches(".exe").to_owned())
}

/// The apps with sound to share, by name, without this one.
pub fn apps() -> Vec<App> {
    let pids =
        with_com(|| playing().inspect_err(|e| tracing::warn!(error = %e, "can't list sound sessions")))
            .and_then(Result::ok)
            .unwrap_or_default();
    let all = processes();
    let own = std::process::id();
    let mut roots: Vec<u32> = pids.into_iter().map(|p| root(&all, p)).filter(|&p| p != own).collect();
    roots.sort_unstable();
    roots.dedup();
    let mut apps: Vec<App> = roots
        .into_iter()
        .filter_map(|id| all.get(&id).map(|(_, file)| App { id, name: title(id, file) }))
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Starts capturing what `pid` and its child processes play.
fn open(pid: u32) -> windows::core::Result<(IAudioClient, IAudioCaptureClient)> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Never dropped: it only borrows `params`.
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw const params).cast_mut().cast(),
                    },
                },
            }),
        },
    });
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: nectarlink_core::CALLS_AUDIO_RATE,
        nAvgBytesPerSec: nectarlink_core::CALLS_AUDIO_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let (done, activated) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(done).into();
    // SAFETY: `params` and `variant` outlive the activation, waited for below.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )?;
        activated
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let mut result = windows::core::HRESULT(0);
        let mut unknown: Option<IUnknown> = None;
        operation.GetActivateResult(&mut result, &mut unknown)?;
        result.ok()?;
        let client: IAudioClient =
            unknown.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.cast()?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            200_000,
            0,
            &format,
            None,
        )?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok((client, capture))
    }
}

/// Records until dropped.
pub struct Capture {
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Starts capturing app `pid`; `on_pcm` gets each piece as it comes, on the
    /// capture's thread. Nothing comes while the app is quiet.
    pub fn start(pid: u32, mut on_pcm: impl FnMut(Vec<u8>) + Send + 'static) -> Result<Capture, String> {
        let running = Arc::new(AtomicBool::new(true));
        let (ready, started) = mpsc::channel();
        let keep = running.clone();
        let thread = std::thread::Builder::new()
            .name("app-sound".into())
            .spawn(move || {
                // SAFETY: COM for this thread only, undone below.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                match open(pid) {
                    Ok((client, capture)) => {
                        let _ = ready.send(Ok(()));
                        while keep.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(10));
                            super::audio_in::drain(&capture, &mut on_pcm);
                        }
                        // SAFETY: the client this thread started.
                        let _ = unsafe { client.Stop() };
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e.to_string()));
                    }
                }
                if com {
                    // SAFETY: balances the CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| e.to_string())?;
        match started.recv().unwrap_or_else(|_| Err("the capture thread ended".into())) {
            Ok(()) => Ok(Capture { running, thread: Some(thread) }),
            Err(e) => {
                let _ = thread.join();
                Err(e)
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_of_the_same_program_counts_as_its_parent() {
        let all = HashMap::from([
            (1, (0, "explorer.exe".to_owned())),
            (2, (1, "chrome.exe".to_owned())),
            (3, (2, "chrome.exe".to_owned())),
        ]);
        assert_eq!(root(&all, 3), 2);
        assert_eq!(root(&all, 1), 1);
    }
}
