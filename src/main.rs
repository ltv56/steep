use std::env;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use steep::app::{drop_own_console, single_instance, tell};
use steep::autostart;
use steep::capture::{CaptureSource, capture_selection};
use steep::chinese::{Cedict, contains_cjk};
use steep::dict::{LocalDict, default_dicts_dir};
use steep::export::{to_anki_tsv, to_csv, write_export};
use steep::hotkey::{DEFAULT_DOUBLE_TAP_MS, VK_CAPITAL_CODE, watch_double_tap};
use steep::llm::{
    CONFIG_TEMPLATE, LlmConfig, LookupResult, LookupService, OpenAiCompatClient,
    default_config_path, lookup_with_policy,
};
use steep::output::{DEFAULT_OUTPUT_MIN_REPS, OpenAiCompatGrader, OutputFeedback, OutputService};
use steep::overlay::{
    ExternalLookupRequest, IpcSendStatus, OverlayHandle, SaveCallback, TrayOptions,
    send_lookup_to_daemon,
};
use steep::review::{
    DEFAULT_MAX_NEW_PER_DAY, DEFAULT_MAX_REVIEW_PER_DAY, DEFAULT_SESSION_CARDS, Rating, make_cloze,
    schedule_review, word_hint, write_edgebar_status,
};
use steep::review_overlay::run_review_popup;
use steep::storage::{CardType, ContextSource, Store, default_data_dir, default_db_path, unix_now};
use steep::subtitle::{format_timestamp, load_subtitles};
use steep::topics::{
    OpenAiCompatSpeakingGrader, TopicBank, enable_topic_deck, submit_speaking_answer,
};
use steep::tray::TrayAction;
use steep::welcome::{Start, show_welcome};
use steep::wordbook::{bring_forward, run_wordbook};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tell(&err);
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cli_offline = raw_args.iter().any(|a| a == "--offline");
    let args: Vec<String> = raw_args.into_iter().filter(|a| a != "--offline").collect();

    if args.is_empty() {
        return cmd_daemon(cli_offline);
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("steep {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    match args[0].as_str() {
        "--daemon" => cmd_daemon(cli_offline),
        "--lookup" => {
            let text = args
                .get(1)
                .ok_or_else(|| "missing text after --lookup".to_string())?;
            let context = args
                .windows(2)
                .find(|w| w[0] == "--context")
                .map(|w| w[1].as_str());
            cmd_lookup(text, context, &CaptureSource::default(), cli_offline)
        }
        "--lookup-popup" => {
            let text = args
                .get(1)
                .ok_or_else(|| "missing text after --lookup-popup".to_string())?;
            cmd_lookup_popup(text, cli_offline)
        }
        "--history" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            cmd_history(limit)
        }
        "--review" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(DEFAULT_SESSION_CARDS);
            cmd_review_popup(limit)
        }
        "--review-cli" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(DEFAULT_SESSION_CARDS);
            cmd_review(limit)
        }
        "--status" => cmd_status(),
        "--write" => cmd_write(args.get(1).map(|s| s.as_str())),
        "--journal" => cmd_journal(args.get(1).map(|s| s.as_str()).unwrap_or("en")),
        "--outputs" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            cmd_outputs(limit)
        }
        "--topics" => cmd_topics(&args[1..]),
        "--speak" => cmd_speak(&args[1..]),
        "--sub" => {
            let path = args
                .get(1)
                .ok_or_else(|| "missing subtitle path after --sub".to_string())?;
            cmd_subtitle(path, cli_offline)
        }
        "--fluency" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            cmd_fluency(limit)
        }
        "--wordbook" => cmd_wordbook(),
        "--words" => cmd_words(&args[1..]),
        "--word-edit" => cmd_word_edit(&args[1..]),
        "--word-merge" => cmd_word_merge(&args[1..]),
        "--word-delete" => cmd_word_delete(&args[1..]),
        "--export" => cmd_export(&args[1..]),
        "--download-dicts" => {
            show_welcome(Start::Dictionaries, &|| {});
            Ok(())
        }
        "--welcome" => {
            show_welcome(Start::Default, &|| {});
            Ok(())
        }
        "--watch" => cmd_watch(),
        other => Err(format!("unknown option '{other}' (run with --help)")),
    }
}

fn due_today(db_path: &std::path::Path) -> usize {
    Store::open(db_path)
        .and_then(|store| {
            store.due_counts(
                unix_now(),
                DEFAULT_MAX_NEW_PER_DAY,
                DEFAULT_MAX_REVIEW_PER_DAY,
            )
        })
        .map_or(0, |summary| summary.total_due)
}

fn refresh_edgebar_status(store: &Store) {
    if let Ok(summary) = store.due_counts(
        unix_now(),
        DEFAULT_MAX_NEW_PER_DAY,
        DEFAULT_MAX_REVIEW_PER_DAY,
    ) {
        let _ = write_edgebar_status(&summary);
    }
}

/// One daemon per data folder, so a test profile can run beside the real one.
fn daemon_name() -> String {
    let dir = default_db_path().to_string_lossy().to_lowercase();
    format!("Local\\steep-daemon-{}", dir.replace('\\', "/"))
}

fn cmd_daemon(cli_offline: bool) -> Result<(), String> {
    drop_own_console();
    let Some(_instance) = single_instance(&daemon_name())? else {
        tell("steep đang chạy rồi. Xem biểu tượng ở khay hệ thống.");
        return Ok(());
    };
    let cfg = LlmConfig::load_optional().unwrap_or_else(|e| {
        tell(&e);
        None
    });
    let initial_offline = cli_offline || cfg.as_ref().is_some_and(|c| c.offline_only);
    let offline_flag = Arc::new(AtomicBool::new(initial_offline));
    let dicts = Dicts::load();
    let first_run =
        !initial_offline && cfg.is_none() && dicts.cedict.is_none() && dicts.local.is_none();
    let db_path = default_db_path();

    if let Ok(store) = Store::open(&db_path) {
        refresh_edgebar_status(&store);
    }

    let on_save = save_callback(db_path.clone());

    let has_cedict = dicts.cedict.is_some();
    let lookups = Lookups {
        db_path: db_path.clone(),
        dicts: Arc::new(RwLock::new(Arc::new(dicts))),
    };
    let shared_dicts = Arc::clone(&lookups.dicts);
    if first_run {
        // On a thread: the window must not hold up the hotkey and the tray icon.
        let dicts = Arc::clone(&shared_dicts);
        std::thread::spawn(move || setup(&dicts, Start::Default));
    }
    let ext_offline = Arc::clone(&offline_flag);
    let (ext_tx, ext_rx) = std::sync::mpsc::channel::<ExternalLookupRequest>();
    let on_external = Arc::new(move |req: ExternalLookupRequest| {
        let _ = ext_tx.send(req);
    });

    let due_db = db_path.clone();
    let tray_opts = TrayOptions {
        due: Arc::new(move || due_today(&due_db)),
        offline_flag: Arc::clone(&offline_flag),
        on_action: Arc::new(move |action| match action {
            TrayAction::Review => {
                let _ = cmd_review_popup(DEFAULT_SESSION_CARDS);
            }
            TrayAction::Words => open_wordbook(),
            TrayAction::ToggleOffline => {}
            TrayAction::OpenConfig => open_config(),
            TrayAction::OpenDicts => open_dicts(),
            TrayAction::ToggleAutostart => toggle_autostart(),
            TrayAction::DownloadDicts => setup(&shared_dicts, Start::Dictionaries),
            TrayAction::Welcome => setup(&shared_dicts, Start::Default),
            TrayAction::Quit => std::process::exit(0),
        }),
    };

    let overlay = OverlayHandle::spawn_full(Some(on_save), Some(on_external), Some(tray_opts))?;

    let ext_overlay = overlay.clone();
    let ext_lookups = lookups.clone();
    std::thread::spawn(move || {
        while let Ok(req) = ext_rx.recv() {
            let id = ext_overlay.show_loading(&req.text);
            let src = CaptureSource {
                app_name: Some("external".into()),
                window_title: None,
                source_url: None,
            };
            let offline = ext_offline.load(Ordering::Relaxed) || req.offline_only;
            ext_lookups.spawn(ext_overlay.clone(), id, req.text, None, src, offline);
        }
    });

    println!(
        "steep running (double-tap CapsLock within {}ms, offline={}, CC-CEDICT={}). DB: {}",
        DEFAULT_DOUBLE_TAP_MS,
        initial_offline,
        if has_cedict { "loaded" } else { "not found" },
        db_path.display()
    );

    watch_double_tap(
        VK_CAPITAL_CODE,
        Duration::from_millis(DEFAULT_DOUBLE_TAP_MS),
        move || match capture_selection() {
            Ok(Some(sel)) => {
                let id = overlay.show_loading_at_selection(&sel.text, sel.bounds);
                let offline = offline_flag.load(Ordering::Relaxed);
                lookups.spawn(
                    overlay.clone(),
                    id,
                    sel.text,
                    sel.context,
                    sel.source,
                    offline,
                );
            }
            Ok(None) => {}
            Err(e) => {
                let id = overlay.show_loading("");
                overlay.show_error(id, &e);
            }
        },
    )
}

fn setup(shared: &RwLock<Arc<Dicts>>, start: Start) {
    show_welcome(start, &|| {
        let fresh = Arc::new(Dicts::load());
        if let Ok(mut current) = shared.write() {
            *current = fresh;
        }
    });
}

/// The wordbook runs as its own process, so closing it gives all its memory back.
fn open_wordbook() {
    let opened = env::current_exe().and_then(|exe| {
        Command::new(exe)
            .arg("--wordbook")
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
    });
    if let Err(e) = opened {
        tell(&format!("Không mở được sổ từ: {e}"));
    }
}

/// One wordbook per data folder; opening it again brings it to the front.
fn cmd_wordbook() -> Result<(), String> {
    drop_own_console();
    let name = daemon_name().replace("steep-daemon", "steep-wordbook");
    let Some(_instance) = single_instance(&name)? else {
        bring_forward();
        return Ok(());
    };
    run_wordbook(&default_db_path())
}

fn toggle_autostart() {
    let toggled = if autostart::registered(autostart::RUN_KEY).is_some() {
        autostart::set(autostart::RUN_KEY, None)
    } else {
        autostart::own_command()
            .and_then(|command| autostart::set(autostart::RUN_KEY, Some(&command)))
    };
    if let Err(e) = toggled {
        tell(&format!("Không đổi được khởi động cùng Windows: {e}"));
    }
}

fn open_config() {
    let path = default_config_path();
    if !path.exists() {
        let written = std::fs::create_dir_all(default_data_dir())
            .and_then(|()| std::fs::write(&path, CONFIG_TEMPLATE));
        if let Err(e) = written {
            return tell(&format!("Không tạo được {}: {e}", path.display()));
        }
    }
    open_with("notepad.exe", &path);
}

fn open_dicts() {
    let dir = default_dicts_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return tell(&format!("Không tạo được {}: {e}", dir.display()));
    }
    open_with("explorer.exe", &dir);
}

fn open_with(program: &str, path: &std::path::Path) {
    if let Err(e) = std::process::Command::new(program).arg(path).spawn() {
        tell(&format!("Không mở được {}: {e}", path.display()));
    }
}

fn save_callback(db_path: PathBuf) -> SaveCallback {
    Arc::new(move |res: LookupResult, saved: bool| {
        let store = Store::open(&db_path)?;
        apply_save(&store, &res, saved)?;
        refresh_edgebar_status(&store);
        Ok(())
    })
}

/// What the popup's save button does to the cards.
fn apply_save(store: &Store, res: &LookupResult, saved: bool) -> Result<(), String> {
    let lang = card_lang(&res.headword);
    if saved {
        let ai_ex = res.examples.first().map(|s| s.as_str());
        store.save_cards_for_word_with_sources(
            &res.headword,
            &res.meaning,
            res.ipa.as_deref(),
            res.source_sentence
                .as_deref()
                .or(res.context_sentence.as_deref()),
            ai_ex,
            lang,
            unix_now(),
        )?;
    } else {
        store.delete_sense(&res.headword, &res.meaning, lang)?;
    }
    Ok(())
}

fn card_lang(headword: &str) -> &'static str {
    if contains_cjk(headword) { "zh" } else { "en" }
}

/// Which of the popup's meanings are saved, and the saved ones it does not show.
fn saved_on_screen(store: &Store, res: &LookupResult) -> (Vec<bool>, Vec<String>) {
    let lang = card_lang(&res.headword);
    // One entry for a result without senses to pick from.
    let shown: Vec<String> = (0..res.pickable_senses().len().max(1))
        .map(|row| res.picked(row).meaning)
        .collect();
    let saved = shown
        .iter()
        .map(|m| {
            store
                .has_saved_sense(&res.headword, m, lang)
                .unwrap_or(false)
        })
        .collect();
    let others = store
        .other_meanings(&res.headword, &shown, lang)
        .unwrap_or_default();
    (saved, others)
}

/// The offline dictionaries, loaded again after a download.
struct Dicts {
    cedict: Option<Cedict>,
    local: Option<LocalDict>,
}

impl Dicts {
    fn load() -> Self {
        Self {
            cedict: Cedict::load_default(),
            local: LocalDict::load_default(),
        }
    }
}

/// What one popup lookup needs. Each runs on its own thread so a slow one
/// does not hold up the next.
#[derive(Clone)]
struct Lookups {
    db_path: PathBuf,
    dicts: Arc<RwLock<Arc<Dicts>>>,
}

impl Lookups {
    fn spawn(
        &self,
        overlay: OverlayHandle,
        id: u64,
        text: String,
        context: Option<String>,
        source: CaptureSource,
        offline: bool,
    ) {
        let lookups = self.clone();
        std::thread::spawn(move || {
            lookups.run(&overlay, id, &text, context.as_deref(), &source, offline)
        });
    }

    fn run(
        &self,
        overlay: &OverlayHandle,
        id: u64,
        text: &str,
        context: Option<&str>,
        source: &CaptureSource,
        offline: bool,
    ) {
        let outcome = Store::open(&self.db_path).and_then(|store| {
            // Read each time, so a key typed into the config works without a restart.
            let cfg = LlmConfig::load_optional()?;
            // A copy of the handle, so a slow request does not hold the lock.
            let dicts = self.dicts.read().map_err(|e| e.to_string())?.clone();
            let (res, _) = perform_lookup(
                &store,
                cfg.as_ref(),
                dicts.cedict.as_ref(),
                dicts.local.as_ref(),
                offline,
                text,
                context,
                source,
            )?;
            // The count belongs to the selection, not to the phrase picked from a sentence.
            let count = if res.is_sentence_result() {
                1
            } else {
                store.lookup_count_for_word(text).unwrap_or(1)
            };
            let (saved, others) = saved_on_screen(&store, &res);
            Ok((res, count, saved, others))
        });
        match outcome {
            Ok((res, count, saved, others)) => {
                overlay.show_result_with_meta(id, res, count, saved, others)
            }
            Err(e) => overlay.show_error(id, &e),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn perform_lookup(
    store: &Store,
    cfg: Option<&LlmConfig>,
    cedict: Option<&Cedict>,
    local_dict: Option<&LocalDict>,
    offline_only: bool,
    text: &str,
    context: Option<&str>,
    source: &CaptureSource,
) -> Result<(LookupResult, bool), String> {
    let effective_offline = offline_only || cfg.is_some_and(|c| c.offline_only);
    let target_lang = cfg.map(|c| c.target_lang.as_str()).unwrap_or("vi");
    let client = if effective_offline {
        None
    } else {
        cfg.map(|c| OpenAiCompatClient::new(c.clone()))
    };
    lookup_with_policy(
        store,
        client.as_ref(),
        cedict,
        local_dict,
        effective_offline,
        text,
        context,
        source,
        target_lang,
    )
}

fn cmd_lookup(
    text: &str,
    context: Option<&str>,
    source: &CaptureSource,
    cli_offline: bool,
) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let cfg = LlmConfig::load_optional()?;
    let cedict = Cedict::load_default();
    let local_dict = LocalDict::load_default();
    let (result, from_cache) = perform_lookup(
        &store,
        cfg.as_ref(),
        cedict.as_ref(),
        local_dict.as_ref(),
        cli_offline,
        text,
        context,
        source,
    )?;
    print_result(&result, from_cache);
    Ok(())
}

fn cmd_lookup_popup(text: &str, cli_offline: bool) -> Result<(), String> {
    let cfg = LlmConfig::load().ok();
    let offline_only = cli_offline || cfg.as_ref().is_some_and(|c| c.offline_only);

    match send_lookup_to_daemon(text, offline_only) {
        IpcSendStatus::Delivered => return Ok(()),
        IpcSendStatus::TimedOut(err) => return Err(err),
        IpcSendStatus::DaemonNotRunning => {}
    }

    // Confirmed daemon is not running -> run a one-shot standalone passive popup.
    let db_path = default_db_path();
    let dicts = Dicts::load();

    let overlay = OverlayHandle::spawn_with_save(Some(save_callback(db_path.clone())))?;
    let id = overlay.show_loading(text);
    let src = CaptureSource {
        app_name: Some("external".into()),
        window_title: None,
        source_url: None,
    };
    let lookups = Lookups {
        db_path,
        dicts: Arc::new(RwLock::new(Arc::new(dicts))),
    };
    lookups.run(&overlay, id, text, None, &src, offline_only);

    // Keep the one-shot popup alive until dismissed by Esc or outside click.
    while overlay.is_visible() {
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}

fn cmd_history(limit: usize) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let entries = store.recent_lookups(limit)?;
    if entries.is_empty() {
        println!("No lookups yet.");
        return Ok(());
    }
    for e in entries {
        let src = e.app_name.as_deref().unwrap_or("-");
        println!("[{}] {} — {} ({})", e.id, e.query, e.meaning, src);
    }
    Ok(())
}

fn cmd_status() -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let summary = store.due_counts(
        unix_now(),
        DEFAULT_MAX_NEW_PER_DAY,
        DEFAULT_MAX_REVIEW_PER_DAY,
    )?;
    let stats = store.competence_stats()?;
    write_edgebar_status(&summary)?;
    println!(
        "Due today: {} ({} new, {} review)",
        summary.total_due, summary.due_new, summary.due_review
    );
    println!(
        "Steeped (>30d): {} words | Active outputs: {}",
        stats.steeped_words, stats.active_outputs
    );
    Ok(())
}

fn cmd_write(word_arg: Option<&str>) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let cfg = LlmConfig::load()?;
    let native_lang = cfg.target_lang.clone();
    let grader = OpenAiCompatGrader::new(cfg);
    let svc = OutputService::new(&store, &grader, native_lang);

    let (card_id, target_word, meaning, lang) = match word_arg {
        Some(w) => {
            let lang = if contains_cjk(w) { "zh" } else { "en" }.to_string();
            (None, w.trim().to_string(), None, lang)
        }
        None => {
            let ready = store.output_ready_cards(DEFAULT_OUTPUT_MIN_REPS, 1)?;
            let Some(card) = ready.into_iter().next() else {
                println!(
                    "No output-ready cards yet (review a saved card at least {} times, or pass `--write <word>`).",
                    DEFAULT_OUTPUT_MIN_REPS
                );
                return Ok(());
            };
            (Some(card.id), card.headword, Some(card.meaning), card.lang)
        }
    };

    println!("Write a sentence using: {target_word}");
    if let Some(m) = &meaning {
        println!("  ({m})");
    }
    print!("> ");
    let _ = io::stdout().flush();

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("failed to read input: {e}"))?;
    let sentence = line.trim();
    if sentence.is_empty() {
        println!("Cancelled.");
        return Ok(());
    }

    let fb = svc.submit_sentence(card_id, &target_word, meaning.as_deref(), sentence, &lang)?;
    print_feedback(&fb);

    // Swain's modified output: let the learner immediately retry once if not yet natural/correct.
    if !fb.is_correct {
        print!("\nThử viết lại 1 lần nữa? (Enter để bỏ qua): ");
        let _ = io::stdout().flush();
        let mut retry = String::new();
        if io::stdin().read_line(&mut retry).is_ok() {
            let revised = retry.trim();
            if !revised.is_empty() {
                let fb2 =
                    svc.submit_sentence(card_id, &target_word, meaning.as_deref(), revised, &lang)?;
                print_feedback(&fb2);
            }
        }
    }
    Ok(())
}

fn cmd_journal(lang: &str) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let cfg = LlmConfig::load()?;
    let native_lang = cfg.target_lang.clone();
    let grader = OpenAiCompatGrader::new(cfg);
    let svc = OutputService::new(&store, &grader, native_lang);

    println!("3-sentence daily journal ({lang}). Enter an empty line when done:");
    let stdin = io::stdin();
    let mut lines = Vec::new();
    for i in 1..=5 {
        print!("{i}> ");
        let _ = io::stdout().flush();
        let mut buf = String::new();
        if stdin.read_line(&mut buf).is_err() {
            break;
        }
        let t = buf.trim();
        if t.is_empty() {
            break;
        }
        lines.push(t.to_string());
    }
    if lines.is_empty() {
        println!("Cancelled.");
        return Ok(());
    }
    let entry = lines.join(" ");
    let fb = svc.submit_journal(&entry, lang)?;
    print_feedback(&fb);
    Ok(())
}

fn cmd_outputs(limit: usize) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let rows = store.recent_outputs(limit)?;
    if rows.is_empty() {
        println!("No outputs recorded yet.");
        return Ok(());
    }
    for r in rows {
        let mark = if r.is_correct { "✓" } else { "✗" };
        let label = r.target_word.as_deref().unwrap_or_else(|| r.kind.as_str());
        println!("[{}] {mark} ({}) {}", r.id, label, r.user_text);
        println!("    → {}", r.corrected_text);
    }
    Ok(())
}

fn print_feedback(fb: &OutputFeedback) {
    let status = if fb.is_correct {
        "✓ Đạt"
    } else {
        "✗ Cần sửa"
    };
    println!("\n{status}");
    println!("  Tự nhiên hơn: {}", fb.natural_version);
    println!("  Nhận xét:     {}", fb.explanation);
}

fn cmd_topics(args: &[String]) -> Result<(), String> {
    let bank = TopicBank::load()?;
    let sub = args.first().map(|s| s.as_str()).unwrap_or("today");

    match sub {
        "today" => {
            if let Some(t) = bank.daily_topic(unix_now()) {
                println!(
                    "Today's topic: [{}] {} ({} phrases, {} prompts)",
                    t.id,
                    t.label,
                    t.phrases.len(),
                    t.prompt_count()
                );
                println!("  Enable deck: steep --topics enable {}", t.slug);
                println!("  Practice:    steep --speak {}", t.slug);
            }
            Ok(())
        }
        "list" => {
            for t in &bank.topics {
                println!(
                    "{:>2}. {:<28} ({} phrases, {} prompts)  [{}]",
                    t.id,
                    t.label,
                    t.phrases.len(),
                    t.prompt_count(),
                    t.slug
                );
            }
            Ok(())
        }
        "enable" => {
            let q = args
                .get(1)
                .ok_or_else(|| "missing topic id or slug after `--topics enable`".to_string())?;
            let topic = bank
                .find_topic(q)
                .ok_or_else(|| format!("topic '{q}' not found (run `--topics list`)"))?;
            let store = Store::open(&default_db_path())?;
            let added = enable_topic_deck(&store, topic, unix_now())?;
            refresh_edgebar_status(&store);
            println!(
                "Enabled topic '{}' ({} cards added/updated in FSRS deck).",
                topic.label, added
            );
            Ok(())
        }
        other => Err(format!(
            "unknown --topics subcommand '{other}' (use: today, list, enable <topic>)"
        )),
    }
}

fn cmd_speak(args: &[String]) -> Result<(), String> {
    let bank = TopicBank::load()?;
    let topic = match args.first() {
        Some(q) => bank
            .find_topic(q)
            .ok_or_else(|| format!("topic '{q}' not found (run `--topics list`)"))?,
        None => bank
            .daily_topic(unix_now())
            .ok_or_else(|| "no topics available".to_string())?,
    };
    let style = args.get(1).map(|s| s.as_str()).unwrap_or("short");
    let (style_label, prompt) = match style {
        "long" | "2" => ("Long turn", topic.long_prompts.first()),
        "discuss" | "3" => ("Discussion", topic.discussion_prompts.first()),
        _ => ("Quick chat", topic.short_prompts.first()),
    };
    let q = prompt.ok_or_else(|| format!("no {style_label} prompt for {}", topic.label))?;

    println!("{} — {}", topic.label, style_label);
    println!("{}\n", q.prompt);
    println!("Type your response (empty line to finish):");

    let stdin = io::stdin();
    let mut lines = Vec::new();
    loop {
        let mut buf = String::new();
        if stdin.read_line(&mut buf).is_err() {
            break;
        }
        let t = buf.trim();
        if t.is_empty() {
            break;
        }
        lines.push(t.to_string());
    }
    if lines.is_empty() {
        println!("Cancelled.");
        return Ok(());
    }
    let answer = lines.join(" ");
    let cfg = LlmConfig::load()?;
    let native_lang = cfg.target_lang.clone();
    let grader = OpenAiCompatSpeakingGrader::new(cfg);
    let store = Store::open(&default_db_path())?;
    let fb = submit_speaking_answer(&store, &grader, topic, &q.prompt, &answer, &native_lang)?;

    println!("\nFeedback:");
    println!("  Rõ ý:      {}", fb.clarity);
    println!("  Dùng từ:   {}", fb.word_choice);
    println!("  Ngữ pháp:  {}", fb.grammar);
    if !fb.suggested_phrases.is_empty() {
        println!("  Gợi ý cụm: {}", fb.suggested_phrases.join(", "));
    }
    println!("  Cách nói tự nhiên hơn:\n    {}", fb.natural_rewrite);
    Ok(())
}

fn cmd_subtitle(path_str: &str, cli_offline: bool) -> Result<(), String> {
    let path = std::path::Path::new(path_str);
    let cues = load_subtitles(path)?;
    if cues.is_empty() {
        println!("No subtitle cues found in {}", path.display());
        return Ok(());
    }

    let store = Store::open(&default_db_path())?;
    let cfg = LlmConfig::load().ok();
    let cedict = Cedict::load_default();
    let local_dict = LocalDict::load_default();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string);

    println!(
        "Loaded {} subtitle lines from {}. Commands: Enter=next, l <word>=lookup+save, q=quit",
        cues.len(),
        path.display()
    );

    let stdin = io::stdin();
    let mut line = String::new();
    for cue in &cues {
        println!(
            "\n[{}/{}] [{} → {}]",
            cue.index,
            cues.len(),
            format_timestamp(cue.start_ms),
            format_timestamp(cue.end_ms)
        );
        println!("  {}", cue.text);

        loop {
            print!("  (Enter next / l <word> lookup & save / q quit): ");
            let _ = io::stdout().flush();
            line.clear();
            if stdin.read_line(&mut line).is_err() {
                return Ok(());
            }
            let cmd = line.trim();
            if cmd.is_empty() {
                break;
            }
            if cmd.eq_ignore_ascii_case("q") {
                return Ok(());
            }
            if let Some(word) = cmd.strip_prefix("l ").map(str::trim)
                && !word.is_empty()
            {
                let src = CaptureSource {
                    app_name: Some("subtitle".into()),
                    window_title: file_name.clone(),
                    source_url: None,
                };
                match perform_lookup(
                    &store,
                    cfg.as_ref(),
                    cedict.as_ref(),
                    local_dict.as_ref(),
                    cli_offline,
                    word,
                    Some(&cue.text),
                    &src,
                ) {
                    Ok((res, cached)) => {
                        print_result(&res, cached);
                        match store.save_cards_for_word(
                            &res.headword,
                            &res.meaning,
                            res.ipa.as_deref(),
                            Some(&cue.text),
                            card_lang(&res.headword),
                            unix_now(),
                        ) {
                            Ok(0) => println!("  Already saved with another meaning, not changed."),
                            Ok(_) => {
                                refresh_edgebar_status(&store);
                                println!("  ✓ Saved card with subtitle context.");
                            }
                            Err(_) => {}
                        }
                    }
                    Err(e) => eprintln!("  lookup error: {e}"),
                }
            }
        }
    }
    Ok(())
}

fn cmd_fluency(limit: usize) -> Result<(), String> {
    let store = Store::open(&default_db_path())?;
    let items = store.fluency_sentences(limit)?;
    if items.is_empty() {
        println!("No familiar sentences yet (review a few saved cards first).");
        return Ok(());
    }
    println!(
        "Fluency sprint ({} familiar sentences — read aloud smoothly at natural speed):\n",
        items.len()
    );
    let stdin = io::stdin();
    let mut buf = String::new();
    for (i, (hw, sentence)) in items.iter().enumerate() {
        println!("[{}/{}] ({hw})  {sentence}", i + 1, items.len());
        print!("  [Enter for next, q to stop] ");
        let _ = io::stdout().flush();
        buf.clear();
        if stdin.read_line(&mut buf).is_err() || buf.trim().eq_ignore_ascii_case("q") {
            break;
        }
    }
    Ok(())
}

fn cmd_words(args: &[String]) -> Result<(), String> {
    let mut lang: Option<&str> = None;
    let mut search: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--lang" {
            lang = args.get(i + 1).map(|s| s.as_str());
            i += 2;
        } else if search.is_none() {
            search = Some(args[i].as_str());
            i += 1;
        } else {
            i += 1;
        }
    }

    let store = Store::open(&default_db_path())?;
    let words = store.list_words(lang, search, 100)?;
    if words.is_empty() {
        println!("No saved words found.");
        return Ok(());
    }
    for w in words {
        let ipa = w
            .ipa
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| format!("  {s}"))
            .unwrap_or_default();
        let note = w
            .note
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| format!("  [{s}]"))
            .unwrap_or_default();
        println!(
            "[{}] {}{} — {}  (reps:{}, S:{:.1}d){}",
            w.lang, w.headword, ipa, w.meaning, w.reps, w.stability, note
        );
    }
    Ok(())
}

fn cmd_word_edit(args: &[String]) -> Result<(), String> {
    let word = args.first().ok_or_else(|| {
        "usage: steep --word-edit <word> [--meaning <text>] [--sense <n>] [--note <text>] [--lang <en|zh>]"
            .to_string()
    })?;
    let meaning = args
        .windows(2)
        .find(|w| w[0] == "--meaning")
        .map(|w| w[1].as_str());
    let note = args
        .windows(2)
        .find(|w| w[0] == "--note")
        .map(|w| w[1].as_str());
    let lang = args
        .windows(2)
        .find(|w| w[0] == "--lang")
        .map(|w| w[1].as_str());

    let sense = match args.iter().position(|a| a == "--sense") {
        Some(i) => Some(
            args.get(i + 1)
                .and_then(|v| v.parse().ok())
                .ok_or("--sense needs a number, as shown by --words")?,
        ),
        None => None,
    };

    let store = Store::open(&default_db_path())?;
    let updated = store.update_word(word, lang, meaning, note, sense)?;
    if updated == 0 {
        return Err(format!("word '{word}' not found in wordbook"));
    }
    println!("Updated '{word}' ({updated} card(s)).");
    Ok(())
}

fn cmd_word_merge(args: &[String]) -> Result<(), String> {
    let canonical = args.first().ok_or_else(|| {
        "usage: steep --word-merge <canonical> <alias> [--lang <en|zh>]".to_string()
    })?;
    let alias = args.get(1).ok_or_else(|| {
        "usage: steep --word-merge <canonical> <alias> [--lang <en|zh>]".to_string()
    })?;
    let lang = args
        .windows(2)
        .find(|w| w[0] == "--lang")
        .map(|w| w[1].as_str())
        .unwrap_or(if contains_cjk(canonical) { "zh" } else { "en" });

    let mut store = Store::open(&default_db_path())?;
    let removed = store.merge_word_forms(canonical, alias, lang)?;
    refresh_edgebar_status(&store);
    println!("Merged '{alias}' into '{canonical}' ({removed} duplicate card(s) removed).");
    Ok(())
}

fn cmd_word_delete(args: &[String]) -> Result<(), String> {
    let word = args
        .first()
        .ok_or_else(|| "usage: steep --word-delete <word> [--lang <en|zh>]".to_string())?;
    let lang = args
        .windows(2)
        .find(|w| w[0] == "--lang")
        .map(|w| w[1].as_str())
        .unwrap_or(if contains_cjk(word) { "zh" } else { "en" });

    let store = Store::open(&default_db_path())?;
    let removed = store.delete_cards_for_word(word, lang)?;
    refresh_edgebar_status(&store);
    if removed == 0 {
        return Err(format!("word '{word}' ({lang}) not found"));
    }
    println!("Deleted '{word}' ({removed} card(s)).");
    Ok(())
}

fn cmd_export(args: &[String]) -> Result<(), String> {
    let fmt = args
        .first()
        .ok_or_else(|| "usage: steep --export <csv|anki> <output-path>".to_string())?
        .to_lowercase();
    let out_path = args
        .get(1)
        .ok_or_else(|| "usage: steep --export <csv|anki> <output-path>".to_string())?;

    let store = Store::open(&default_db_path())?;
    let words = store.list_words(None, None, 100_000)?;
    let content = match fmt.as_str() {
        "csv" => to_csv(&words),
        "anki" | "tsv" => to_anki_tsv(&words),
        other => {
            return Err(format!(
                "unsupported export format '{other}' (use: csv, anki)"
            ));
        }
    };
    write_export(std::path::Path::new(out_path), &content)?;
    println!("Exported {} words ({fmt}) to {out_path}", words.len());
    Ok(())
}

fn cmd_review_popup(limit: usize) -> Result<(), String> {
    let db_path = default_db_path();
    let store = Store::open(&db_path)?;
    let cards = store.due_cards(
        unix_now(),
        DEFAULT_MAX_NEW_PER_DAY,
        DEFAULT_MAX_REVIEW_PER_DAY,
        limit,
    )?;
    run_review_popup(db_path, cards)
}

fn cmd_review(limit: usize) -> Result<(), String> {
    let mut store = Store::open(&default_db_path())?;
    let now = unix_now();
    let cards = store.due_cards(
        now,
        DEFAULT_MAX_NEW_PER_DAY,
        DEFAULT_MAX_REVIEW_PER_DAY,
        limit,
    )?;
    if cards.is_empty() {
        println!("No cards due right now.");
        refresh_edgebar_status(&store);
        return Ok(());
    }

    let total = cards.len();
    let stdin = io::stdin();
    let mut line = String::new();

    for (idx, card) in cards.iter().enumerate() {
        // The wordbook can delete cards while the session runs.
        if !store.has_card(card.id)? {
            continue;
        }
        println!("\n[{}/{}]", idx + 1, total);
        match card.card_type {
            CardType::Cloze => {
                let prompt = card
                    .context
                    .as_deref()
                    .and_then(|c| make_cloze(c, &card.headword))
                    .unwrap_or_else(|| card.headword.clone());
                println!("  {prompt}");
            }
            CardType::WordToMeaning => match &card.ipa {
                Some(ipa) if !ipa.is_empty() => println!("  {}  {}", card.headword, ipa),
                _ => println!("  {}", card.headword),
            },
            CardType::MeaningToWord => {
                println!("  {}  [{}]", card.meaning, word_hint(&card.headword));
            }
            CardType::Listening => match steep::tts::speak_from_console(&card.headword) {
                Ok(()) => println!("  (Nghe và đoán nghĩa)"),
                // No voice for the language, so the word is shown instead.
                Err(_) => println!("  {}", card.headword),
            },
        }

        let tag = match card.context_source {
            ContextSource::AiExample => " [AI Example]",
            _ => "",
        };
        if let Some(sentence) = card.front_sentence() {
            println!("    {sentence}{tag}");
        }

        print!("  [Enter to show answer] ");
        let _ = io::stdout().flush();
        line.clear();
        if stdin.read_line(&mut line).is_err() {
            break;
        }

        println!("  → {} — {}", card.headword, card.meaning);
        if card.front_sentence().is_none()
            && let Some(ctx) = &card.context
            && !ctx.is_empty()
        {
            println!("    {ctx}{tag}");
        }

        let rating = loop {
            print!("  Rate (1 Quên / 2 Khó / 3 Được / 4 Dễ / q thoát): ");
            let _ = io::stdout().flush();
            line.clear();
            if stdin.read_line(&mut line).is_err() {
                return Ok(());
            }
            let t = line.trim();
            if t.eq_ignore_ascii_case("q") {
                refresh_edgebar_status(&store);
                return Ok(());
            }
            if let Ok(d) = t.parse::<u8>()
                && let Some(r) = Rating::from_digit(d)
            {
                break r;
            }
        };

        if !store.has_card(card.id)? {
            println!("  Thẻ này vừa bị xoá.");
            continue;
        }
        let review_now = unix_now();
        let update = schedule_review(card, rating, review_now)?;
        store.record_review(
            card.id,
            card.reps == 0,
            rating as u8,
            update.stability,
            update.difficulty,
            update.scheduled_days,
            update.next_due_at,
            update.is_lapse,
            review_now,
        )?;
        println!("  next in {:.1}d", update.scheduled_days.max(0.0));
    }

    refresh_edgebar_status(&store);
    println!("\nSession complete ({total} cards).");
    Ok(())
}

fn cmd_watch() -> Result<(), String> {
    let cfg = LlmConfig::load()?;
    let target_lang = cfg.target_lang.clone();
    let db_path = default_db_path();
    println!(
        "steep watching double-tap CapsLock ({}ms, terminal only). DB: {}",
        DEFAULT_DOUBLE_TAP_MS,
        db_path.display()
    );

    watch_double_tap(
        VK_CAPITAL_CODE,
        Duration::from_millis(DEFAULT_DOUBLE_TAP_MS),
        move || match capture_selection() {
            Ok(Some(sel)) => {
                let app = sel.source.app_name.as_deref().unwrap_or("unknown");
                println!("\n> \"{}\" ({app})", sel.text);
                match Store::open(&db_path) {
                    Ok(store) => {
                        let client = OpenAiCompatClient::new(cfg.clone());
                        let svc = LookupService::new(&store, &client, target_lang.clone());
                        match svc.lookup(&sel.text, None, &sel.source) {
                            Ok((res, cached)) => print_result(&res, cached),
                            Err(e) => eprintln!("  lookup error: {e}"),
                        }
                    }
                    Err(e) => eprintln!("  db error: {e}"),
                }
            }
            Ok(None) => println!("(no text selected)"),
            Err(e) => eprintln!("capture error: {e}"),
        },
    )
}

fn print_result(r: &LookupResult, from_cache: bool) {
    let tag = if from_cache { " [cache]" } else { "" };
    match &r.ipa {
        Some(ipa) if !ipa.is_empty() => println!("{}  {}{tag}", r.headword, ipa),
        _ => println!("{}{tag}", r.headword),
    }
    if !r.meaning.is_empty() {
        println!("  {}", r.meaning);
    }
    if let Some(tr) = &r.sentence_translation
        && !tr.is_empty()
    {
        println!("  → {tr}");
    }
    for ex in &r.examples {
        println!("  • {ex}");
    }
}

fn print_usage() {
    println!("steep — quick contextual language lookup & FSRS review");
    println!("Usage:");
    println!("  steep [--offline]                          Start passive daemon with overlay");
    println!("  steep --lookup <text> [--context <sent>] [--offline]");
    println!(
        "  steep --lookup-popup <text> [--offline]    Open passive lookup popup (via daemon IPC)"
    );
    println!("  steep --review [N]                         Open passive FSRS review popup");
    println!("  steep --review-cli [N]                     Review up to N due cards in terminal");
    println!(
        "  steep --write [word]                       Practice writing a sentence (LLM graded)"
    );
    println!("  steep --journal [lang]                     3-sentence daily journal (LLM graded)");
    println!(
        "  steep --outputs [N]                        Show recent output practice & corrections"
    );
    println!(
        "  steep --topics [today|list|enable <slug>]  Topic decks (built-in + %LOCALAPPDATA%\\steep\\topics\\)"
    );
    println!(
        "  steep --speak [topic] [short|long|discuss] Natural speaking practice (LLM feedback)"
    );
    println!(
        "  steep --sub <file.srt|.vtt|.ass>           Study & mine words from a subtitle file"
    );
    println!(
        "  steep --fluency [N]                        Read-aloud fluency sprint with known sentences"
    );
    println!("  steep --wordbook                           Open the wordbook window");
    println!("  steep --words [query] [--lang en|zh]       List & search saved wordbook");
    println!("  steep --word-edit <word> [--meaning|--note] Edit a saved word's meaning or note");
    println!(
        "        --sense <n>                           Which meaning, when a word has several"
    );
    println!(
        "  steep --word-merge <canonical> <alias>     Merge inflected form into canonical word"
    );
    println!("  steep --word-delete <word>                 Delete a saved word from wordbook");
    println!("  steep --export <csv|anki> <path>           Export wordbook to CSV or Anki TSV");
    println!("  steep --status                             Show due count & sync edgebar status");
    println!("  steep --history [N]                        Show recent lookups");
    println!("  steep --download-dicts                     Download the offline dictionaries");
    println!("  steep --welcome                            Set an API key or get dictionaries");
    println!("  steep --version                            Show the version");
    println!("  steep --watch                              Terminal-only double-tap watcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_the_database_refuses_is_reported() {
        let path = std::env::temp_dir().join(format!("steep-refused-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let res = LookupResult {
            headword: "run".into(),
            meaning: "chạy".into(),
            ipa: None,
            examples: Vec::new(),
            sentence_translation: None,
            kind: None,
            source_sentence: None,
            context_sentence: None,
            senses: Vec::new(),
        };
        let store = Store::open(&path).unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();

        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(apply_save(&store, &res, true).is_err());
        other.execute_batch("ROLLBACK").unwrap();
        apply_save(&store, &res, true).unwrap();

        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(apply_save(&store, &res, false).is_err());
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(saved_on_screen(&store, &res).0, [true]);
        apply_save(&store, &res, false).unwrap();

        drop((store, other));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_picked_sense_is_the_only_one_saved_and_marked() {
        let store = Store::open_in_memory().unwrap();
        let res = LookupResult {
            headword: "run".into(),
            meaning: "chạy; điều hành".into(),
            ipa: None,
            examples: vec!["They run a shop.".into()],
            sentence_translation: None,
            kind: None,
            source_sentence: None,
            context_sentence: None,
            senses: vec!["chạy".into(), "điều hành".into()],
        };
        apply_save(&store, &res.picked(1), true).unwrap();

        let cards = store.due_cards(unix_now() + 172_800, 10, 10, 10).unwrap();
        // No sentence and no example, so no fill-in-the-blank card.
        assert_eq!(cards.len(), 3);
        assert!(cards.iter().all(|c| c.meaning == "điều hành"));
        assert_eq!(
            saved_on_screen(&store, &res),
            (vec![false, true], Vec::new())
        );

        // A card saved before picking holds the whole string.
        apply_save(&store, &res, true).unwrap();
        assert_eq!(
            saved_on_screen(&store, &res),
            (vec![false, true], vec!["chạy; điều hành".to_string()])
        );
    }

    #[test]
    fn saving_from_the_popup_keeps_the_sentence_on_the_cards() {
        let store = Store::open_in_memory().unwrap();
        let sentence = "She will run the firm.";
        let res = LookupResult {
            headword: "run".into(),
            meaning: "điều hành".into(),
            ipa: None,
            examples: vec!["I run a shop.".into()],
            sentence_translation: Some("Cô ấy sẽ điều hành công ty.".into()),
            kind: Some("word".into()),
            source_sentence: None,
            context_sentence: Some(sentence.into()),
            senses: Vec::new(),
        };
        apply_save(&store, &res, true).unwrap();

        let cards = store.due_cards(unix_now() + 172_800, 10, 10, 10).unwrap();
        assert_eq!(cards.len(), 4);
        for card in cards {
            assert_eq!(
                card.context.as_deref(),
                Some(sentence),
                "{:?}",
                card.card_type
            );
        }
    }
}
