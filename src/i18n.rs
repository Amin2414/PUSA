//! Interface language and Azerbaijani (Azərbaycanca) translations.
//!
//! Windows technical terms (Registry, AppData, Run/RunOnce, Startup, Task
//! Scheduler, File Explorer, Microsoft Defender, .psbu and similar) are kept
//! as users see them in Windows, while the surrounding explanations and
//! actions are written in natural Azerbaijani.

use std::sync::atomic::{AtomicU8, Ordering};

/// Languages offered in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    English,
    Azerbaijani,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::English, Lang::Azerbaijani];

    pub fn label(self) -> &'static str {
        match self {
            Lang::English => "English",
            Lang::Azerbaijani => "Azərbaycanca",
        }
    }

    /// Stable key persisted in `ui-state.json`.
    pub fn key(self) -> &'static str {
        match self {
            Lang::English => "en",
            Lang::Azerbaijani => "az",
        }
    }

    pub fn from_key(key: &str) -> Option<Lang> {
        match key.trim().to_ascii_lowercase().as_str() {
            "en" | "english" => Some(Lang::English),
            "az" | "aze" | "azerbaycanca" | "azərbaycanca" => Some(Lang::Azerbaijani),
            _ => None,
        }
    }
}

static ACTIVE: AtomicU8 = AtomicU8::new(0);

pub fn set_active(lang: Lang) {
    ACTIVE.store(lang as u8, Ordering::Relaxed);
}

pub fn active() -> Lang {
    match ACTIVE.load(Ordering::Relaxed) {
        1 => Lang::Azerbaijani,
        _ => Lang::English,
    }
}

/// Translate one fixed interface string. Unknown strings stay in English so a
/// new label can never make a button empty.
pub fn tr(en: &'static str) -> &'static str {
    if active() == Lang::English {
        return en;
    }
    match en {
        "  Back up apps to one file  " => "Tətbiqləri bir fayla yığ",
        "  Capture an installed app  " => "Quraşdırılmış tətbiqi çək",
        "(none)" => "(yoxdur)",
        "Action" => "Əməliyyat",
        "All applications" => "Bütün tətbiqlər",
        "All installed applications" => "Bütün quraşdırılmış tətbiqlər",
        "All users" => "Bütün istifadəçilər",
        "All users (admin)" => "Bütün istifadəçilər (admin)",
        "Allow inspection" => "Yoxlamaya icazə ver",
        "Also capture AppData (settings)" => "AppData (parametrlər) da çəkilsin",
        "Also shows runtimes, SDKs and other system components." => "Həmçinin runtime, SDK və digər sistem komponentlərini göstərir.",
        "App" => "Tətbiq",
        "App display name:" => "Göstərilən tətbiq adı:",
        "App folder (auto):" => "Tətbiq qovluğu (avtomatik):",
        "App name:" => "Tətbiqin adı:",
        "AppData" => "AppData",
        "AppData stores settings and user data; registry stores the keys apps use." => "AppData parametrləri və istifadəçi məlumatlarını, registry isə tətbiqlərin istifadə etdiyi açarları saxlayır.",
        "Appearance" => "Görünüş",
        "Application / key" => "Tətbiq / açar",
        "Applications" => "Tətbiqlər",
        "Applications in this backup" => "Bu ehtiyat nüsxəsindəki tətbiqlər",
        "At least one tab must stay visible." => "Ən azı bir tab görünən qalmalıdır.",
        "Audit the registry keys, AppData folders and Windows services that belong to installed applications, and see what was left behind after an application was uninstalled. Windows and driver entries are protected and cannot be cleaned." => "Quraşdırılmış tətbiqlərə aid registry açarlarını, AppData qovluqlarını və Windows xidmətlərini yoxlayın və tətbiq silindikdən sonra nə qaldığını görün. Windows və sürücü qeydləri qorunur və təmizlənə bilməz.",
        "Auto-detect & capture registry keys" => "Registry açarlarını avtomatik tap və çək",
        "Autoruns" => "Avtostartlar",
        "Back" => "Geri",
        "Back up installed applications" => "Quraşdırılmış tətbiqlərin ehtiyat nüsxəsini yarat",
        "Backup contents" => "Ehtiyat nüsxəsinin tərkibi",
        "Backup file" => "Ehtiyat nüsxəsi faylı",
        "Block & quarantine threats automatically" => "Təhdidləri avtomatik blokla və karantinə al",
        "Browse..." => "Seç...",
        "Bubble hints explain every tab, button and Settings feature. They run once on first launch; re-enable them here to see the tour again." => "Qabarcıq ipucları hər tabı, düyməni və Tənzimləmələr bölməsini izah edir. İlk açılışda bir dəfə işləyir; turu yenidən görmək üçün buradan aktivləşdirin.",
        "Build a standalone setup for one installed application, or package applications into a single .psbu backup file." => "Bir quraşdırılmış tətbiq üçün müstəqil quraşdırıcı yaradın və ya tətbiqləri bir .psbu ehtiyat nüsxəsi faylına yığın.",
        "Cancel" => "Ləğv et",
        "Cancelled." => "Ləğv edildi.",
        "Cancelled by user." => "İstifadəçi tərəfindən ləğv edildi.",
        "Cancelling..." => "Ləğv edilir...",
        "Stop the running job, end its processes and remove incomplete files." => "İşləyən işi dayandırır, proseslərini bitirir və yarımçıq faylları silir.",
        "  [AppData]" => "  [AppData]",
        "  [admin]" => "  [admin]",
        "  [registry]" => "  [registry]",
        "Cannot open the release page" => "Buraxılış səhifəsi açıla bilmədi",
        "Capture" => "Çək",
        "Capture & Back up" => "Çək və ehtiyat nüsxəsi",
        "Capture & back up applications" => "Tətbiqləri çək və ehtiyat nüsxəsini yarat",
        "Capture & build setup" => "Ehtiyyat nüsxəsini çıxart",
        "Capture options" => "Çəkmə seçimləri",
        "Check again" => "Yenidən yoxla",
        "Check for updates" => "Yeniləmələri yoxla",
        "Check for updates automatically at startup" => "Başlanğıcda yeniləmələri avtomatik yoxla",
        "Checking GitHub for updates..." => "GitHub-da yeniləmələr yoxlanılır...",
        "Choose .psbu file..." => ".psbu faylını seç...",
        "Choose a PickMeApp setup file..." => "PickMeApp quraşdırıcı faylını seç...",
        "Choose a folder to scan for malware" => "Zərərli proqramlar üçün skan ediləcək qovluğu seçin",
        "Clean leftover registry keys, AppData and services?" => "Qalıq registry açarları, AppData və xidmətlər təmizlənsin?",
        "Cleanup" => "Təmizlik",
        "Clear" => "Təmizlə",
        "Clear alerts" => "Xəbərdarlıqları təmizlə",
        "Clear log" => "Hesabatı təmizlə",
        "Clear selection" => "Seçimi təmizlə",
        "Click to see what this entry does and why it is labelled" => "Bu qeydin nə etdiyini və niyə işarələndiyini görmək üçün klikləyin",
        "Close" => "Bağla",
        "Command" => "Əmr",
        "Command / location" => "Əmr / yer",
        "Create Desktop & Start-Menu shortcut to main app" => "Əsas tətbiq üçün İş masası və Başlat menyusu qısayolu yarat",
        "Delete" => "Sil",
        "Delete leftovers" => "Qalıqları sil",
        "Delete permanently" => "Həmişəlik sil",
        "Delete quarantined copy permanently?" => "Karantindəki nüsxə həmişəlik silinsin?",
        "Delete selected files permanently?" => "Seçilmiş fayllar həmişəlik silinsin?",
        "Download & install" => "Endir və quraşdır",
        "Drag & drop a .psbu backup file here" => ".psbu ehtiyat nüsxəsi faylını buraya sürükləyib buraxın",
        "Empty the log panel. The log file on disk keeps its history." => "Hesabat panelini boşaldır. Diskdəki hesabat faylı tarixçəni saxlayır.",
        "Enable animations" => "Animasiyaları aktivləşdir",
        "Entry" => "Qeyd",
        "Extra registry keys (one per line, e.g. HKCU\\Software\\X):" => "Əlavə registry açarları (hər sətirdə bir, məs. HKCU\\Software\\X):",
        "File" => "Fayl",
        "File metadata, attributes and SHA-256/FNV fingerprints" => "Fayl metadatası, atributları və SHA-256/FNV barmaq izləri",
        "File:" => "Fayl:",
        "Filter:" => "Filtr:",
        "Finish" => "Bitir",
        "Folder" => "Qovluq",
        "Guided hints" => "Bələdçi ipucları",
        "Hashes" => "Heşlər",
        "Imported DLLs" => "İdxal edilmiş DLL-lər",
        "Include AppData (application settings and user data)" => "AppData daxil et (tətbiq parametrləri və istifadəçi məlumatları)",
        "Include registry data" => "Registry məlumatlarını daxil et",
        "Include related Task Scheduler tasks" => "Əlaqəli Task Scheduler tapşırıqlarını daxil et",
        "Include scheduled task?" => "Planlaşdırılmış tapşırıq daxil edilsin?",
        "Include this item in the cleanup" => "Bu elementi təmizləməyə daxil et",
        "Include this task in the capture? The default answer is No." => "Bu tapşırıq çəkməyə daxil edilsin? Susmaya görə cavab Xeyr-dir.",
        "Indicators" => "Göstəricilər",
        "Inspect this file in detail?" => "Bu fayl ətraflı yoxlansın?",
        "Inspect..." => "Yoxla...",
        "Inspection report" => "Yoxlama hesabatı",
        "Install scope:" => "Quraşdırma sahəsi:",
        "Installed applications" => "Quraşdırılmış tətbiqlər",
        "Interesting embedded strings" => "Maraqlı daxiletmə sətirləri",
        "Kind" => "Növ",
        "Language:" => "Dil:",
        "Later" => "Sonra",
        "Leftovers" => "Qalıqlar",
        "Location" => "Yer",
        "Log" => "Hesabat",
        "Log panel" => "Hesabat paneli",
        "Main action" => "Əsas əməliyyat",
        "Monitor running processes, core Windows modules and startup entries while PUSA is open." => "PUSA açıq olduqda işləyən prosesləri, əsas Windows modullarını və avtostart qeydlərini izləyir.",
        "Move this file to quarantine." => "Bu faylı karantinə köçür.",
        "Move this tab down" => "Bu tabı aşağı keçir",
        "Move this tab up" => "Bu tabı yuxarı keçir",
        "Next" => "Növbəti",
        "No applications match the filter." => "Filtrlə uyğun tətbiq yoxdur.",
        "No applications match the search." => "Axtarışla uyğun tətbiq yoxdur.",
        "No autostart entries match the filter." => "Filtrlə uyğun avtostart qeydi yoxdur.",
        "No entries match this filter." => "Bu filtrlə uyğun qeyd yoxdur.",
        "No suspicious indicators were found." => "Şübhəli göstərici tapılmadı.",
        "No version resource in this file." => "Bu faylda versiya resursu yoxdur.",
        "Off by default. PUSA asks before including a task it cannot confidently link to the app." => "Susmaya görə söndürülüb. PUSA tətbiqlə əlaqəsini dəqiq müəyyən edə bilmədiyi tapşırığı daxil etməzdən əvvəl soruşur.",
        "Offline malware protection: heuristic file scanning, real-time behavioural monitoring and quarantine. PUSA does not upload files or rely on cloud signatures; every result explains the local indicators behind it." => "Oflayn zərərli proqram qorunması: evristik fayl skanı, real vaxtda davranış izləməsi və karantin. PUSA fayl göndərmir və bulud imzalarından istifadə etmir; hər nəticə arxasındakı yerli göstəriciləri izah edir.",
        "Only High/Medium findings outside Windows and Program Files are touched." => "Yalnız Windows və Program Files xaricindəki Yüksək/Orta tapıntılara toxunulur.",
        "Open a .psbu backup produced by PUSA, choose the applications, and install them offline. Double-clicking a .psbu file also opens it here." => "PUSA ilə yaradılmış .psbu ehtiyat nüsxəsini açın, tətbiqləri seçin və oflayn quraşdırın. .psbu faylına iki dəfə klikləməklə də burada açılır.",
        "Open location" => "Yerini aç",
        "Open release page" => "Buraxılış səhifəsini aç",
        "Open the containing folder" => "Faylın qovluğunu aç",
        "Open this file or its folder in File Explorer" => "Bu faylı və ya qovluğunu File Explorer-da aç",
        "Open this folder in File Explorer" => "Bu qovluğu File Explorer-da aç",
        "Open this service key in Registry Editor" => "Bu xidmət açarını Registry Editor-da aç",
        "Open this key in Registry Editor" => "Bu açarı Registry Editor-da aç",
        "Order tabs by most used" => "Tabları ən çox istifadə olunanlara görə sırala",
        "Output" => "Çıxış",
        "Output setup file:" => "Çıxış quraşdırıcı faylı:",
        "PE sections" => "PE bölmələri",
        "PE sections, imports and embedded command strings (for executables)" => "PE bölmələri, importlar və daxil edilmiş əmr sətirləri (icra olunan fayllar üçün)",
        "PUSA is up to date." => "PUSA ən son versiyadadır.",
        "PUSA will read this file locally and build a report with:" => "PUSA bu faylı yerli oxuyacaq və aşağıdakıları ehtiva edən hesabat yaradacaq:",
        "Package installed applications into one .psbu file, then restore them on another PC without an internet connection." => "Quraşdırılmış tətbiqləri bir .psbu faylına yığın, sonra internet olmadan başqa kompüterdə bərpa edin.",
        "Per-user" => "Yalnız bu istifadəçi",
        "Per-user (no admin)" => "Yalnız bu istifadəçi (admin yox)",
        "Performance" => "Sürət",
        "Pick any folder or drive to scan with the offline heuristics." => "Oflayn evristika ilə skan etmək üçün istənilən qovluq və ya diski seçin.",
        "Programs and services Windows starts automatically: Run/RunOnce keys, Startup folders, scheduled tasks and auto-start services. This list is read-only; PUSA does not change or disable these entries. Click any entry to see what it does, where it points and why it was labelled. Risk labels are local heuristic indicators, not an antivirus verdict." => "Windows-un avtomatik başlatdığı proqram və xidmətlər: Run/RunOnce açarları, Startup qovluqları, planlaşdırılmış tapşırıqlar və avtomatik başlayan xidmətlər. Bu siyahı yalnız oxunur; PUSA bu qeydləri dəyişmir və ya söndürmür. Hər qeydə klikləyərək nə etdiyini, hara işarə etdiyini və niyə belə işarələndiyini görün. Risk etiketləri yerli evristik göstəricilərdir, antivirus hökmü deyil.",
        "Protection" => "Təhlükəsizlik",
        "Protection: Quarantine" => "Təhlükəsizlik: Karantin",
        "Protection: Quick scan" => "Təhlükəsizlik: Sürətli skan",
        "Protection: Real-time alerts" => "Təhlükəsizlik: Real vaxt xəbərdarlıqları",
        "Protection: Real-time monitor" => "Təhlükəsizlik: Real vaxt monitoru",
        "Protection: Remediation guidance" => "Təhlükəsizlik: Təmizləmə təlimatı",
        "Protection: Scan folder" => "Təhlükəsizlik: Qovluq skanı",
        "Protection: Scan results" => "Təhlükəsizlik: Skan nəticələri",
        "Put the file back at its original path" => "Faylı əvvəlki yerinə qaytar",
        "Quarantine" => "Karantinə al",
        "Quarantine is empty." => "Karantin boşdur.",
        "Quick scan" => "Sürətli skan",
        "Real-time protection" => "Real vaxtda qorunma",
        "Real-time protection starts with PUSA when enabled. Windows and Program Files are never modified; locked files are scheduled for deletion at the next restart." => "Real vaxtda qorunma aktiv olduqda PUSA ilə başlayır. Windows və Program Files heç vaxt dəyişdirilmir; kilidli fayllar növbəti yenidən başlatmada silinmək üçün planlaşdırılır.",
        "Real-time protection: OFF" => "Real vaxtda qorunma: SÖNÜLÜ",
        "Real-time protection: ON" => "Real vaxtda qorunma: AKTİV",
        "Refresh" => "Yenilə",
        "Refresh app list" => "Tətbiq siyahısını yenilə",
        "Registry, AppData & services" => "Registry, AppData və xidmətlər",
        "Registry & AppData" => "Registry və AppData",
        "Release notes" => "Buraxılış qeydləri",
        "Release to open this backup in PUSA" => "Bu ehtiyat nüsxəsini PUSA-da açmaq üçün buraxın",
        "Remediation guidance: what to do if something was found" => "Təmizləmə təlimatı: bir şey tapılarsa nə etməli",
        "Remove the stored copy forever" => "Saxlanılan nüsxəni həmişəlik sil",
        "Reorder with ↑/↓, uncheck Show to hide a tab. Usage counts presses of each tab's main action button (not visits), and ties keep your manual order." => "↑/↓ ilə sıranı dəyişin, tabı gizlətmək üçün Show işarəsini götürün. İstifadə sayı hər tabın əsas əməliyyat düyməsinin basılmasını göstərir (keçidlər yox), bərabərlikdə əl ilə düzülüş qalır.",
        "Replay guided hints" => "Bələdçini yenidən göstər",
        "Rescan autoruns" => "Avtostartları yenidən yoxla",
        "Rescan the data shown on this tab, clear the log and drop the current selection." => "Bu tabda göstərilən məlumatı yenidən skan edir, hesabatı təmizləyir və cari seçimi ləğv edir.",
        "Reset tab order & usage" => "Tab sırasını və statistikasını sıfırla",
        "Restore" => "Bərpa et",
        "Restore from a backup" => "Ehtiyat nüsxəsindən bərpa et",
        "Restore the default tab order, keep Autoruns, Protection and UnpackPMA hidden and clear the use counters." => "Standart tab sırasını bərpa et, Avtostartlar, Təhlükəsizlik və UnpackPMA tablarını gizli saxla və istifadə sayğaclarını sıfırla.",
        "Scan folder..." => "Qovluğu skan et...",
        "Scanning installed applications..." => "Quraşdırılmış tətbiqlər skan edilir...",
        "Scanning..." => "Skan edilir...",
        "Script lines that match the offline heuristics (for scripts)" => "Oflayn evristikaya uyğun skript sətirləri (skriptlər üçün)",
        "Search:" => "Axtar:",
        "Select all" => "Hamısını seç",
        "Select all leftovers" => "Bütün qalıqları seç",
        "Select none" => "Seçmə",
        "Selected application" => "Seçilmiş tətbiq",
        "Selected applications" => "Seçilmiş tətbiqlər",
        "Settings" => "Tənzimləmələr",
        "Settings: Appearance" => "Tənzimləmələr: Görünüş",
        "Settings: Guided hints" => "Tənzimləmələr: Bələdçi ipucları",
        "Settings: Performance" => "Tənzimləmələr: Sürət",
        "Settings: Protection" => "Tənzimləmələr: Təhlükəsizlik",
        "Settings: Tabs" => "Tənzimləmələr: Tablar",
        "Settings: Updates" => "Tənzimləmələr: Yeniləmələr",
        "Setup source" => "Quraşdırıcı mənbəyi",
        "Show" => "Göstər",
        "Show guided hints" => "Bələdçi ipuclarını göstər",
        "Show or hide this tab in the tab strip." => "Bu tabı tab sırasında göstər və ya gizlət.",
        "Show the guided tour again from the first step." => "Bələdçi turunu ilk addımdan yenidən göstər.",
        "Show:" => "Göstər:",
        "Skip tour" => "Turu keç",
        "Starting the updater..." => "Yeniləyici başladılır...",
        "Startup" => "Avtostart",
        "Status" => "Vəziyyət",
        "Step 1: choose the PickMeApp-packed setup, then rebuild its payload as a standalone installer." => "Addım 1: PickMeApp ilə paketlənmiş quraşdırıcını seçin, sonra onun yükünü müstəqil quraşdırıcı kimi yenidən qurun.",
        "Stop scan" => "Skanı dayandır",
        "Structure" => "Struktur",
        "Tab workspace" => "Tab iş sahəsi",
        "Tabs" => "Tablar",
        "Target file" => "Hədəf fayl",
        "Task" => "Tapşırıq",
        "Terminate suspicious processes, quarantine their files and remove malicious startup entries outside Windows and Program Files." => "Şübhəli prosesləri dayandırır, fayllarını karantinə alır və Windows ilə Program Files xaricindəki zərərli avtostart qeydlərini silir.",
        "The indicators behind the current finding and what they mean" => "Cari tapıntının arxasındakı göstəricilər və onların mənası",
        "The most used tab moves to position 1, the second most used to position 2, and so on. Only presses of a tab's main action button count, and the order applies from the next launch so tabs never move while you work." => "Ən çox istifadə olunan tab 1-ci yerə, ikinci ən çox istifadə olunan 2-ci yerə və s. keçir. Yalnız tabın əsas əməliyyat düyməsinin basılması sayılır və yeni sıra növbəti açılışdan tətbiq olunur ki, iş zamanı tablar yerindən tərpənməsin.",
        "Theme:" => "Mövzu:",
        "Turn animations off on older PCs: screens open instantly and the log updates without the typing effect." => "Köhnə kompüterlərdə animasiyaları söndürün: ekranlar dərhal açılır və hesabat yazma effekti olmadan yenilənir.",
        "Turn off" => "Söndür",
        "Turn on" => "Aktivləşdir",
        "Type" => "Növ",
        "Unpack" => "Aç",
        "Unpack & repack as standalone setup" => "Aç və müstəqil quraşdırıcı kimi yenidən paketlə",
        "Unpack a PickMeApp setup" => "PickMeApp quraşdırıcısını aç",
        "UnpackPMA" => "UnpackPMA",
        "Update available" => "Yeniləmə mövcuddur",
        "Update could not be started" => "Yeniləmə başladıla bilmədi",
        "Update download failed" => "Yeniləmə endirilə bilmədi",
        "Update now" => "İndi yenilə",
        "Updates" => "Yeniləmələr",
        "Version and signature" => "Versiya və imza",
        "Version information and local Authenticode signature status" => "Versiya məlumatı və yerli Authenticode imza vəziyyəti",
        "Watches for core Windows processes launching command/script hosts, suspicious modules loaded into explorer.exe/lsass.exe/etc. (code injection, keylogger hooks) and new Run/RunOnce or Startup-folder entries." => "Əsas Windows proseslərinin əmr/skript hostlarını başlatmasını, explorer.exe/lsass.exe və s. proseslərə yüklənən şübhəli modulları (kod inyeksiyası, keylogger qarmaqları) və yeni Run/RunOnce və ya Startup qovluğu qeydlərini izləyir.",
        "Welcome to PUSA" => "PUSA-ya xoş gəlmisiniz",
        "What it does" => "Nə edir",
        "What to do" => "Nə etməli",
        "When automatic checks are off you can still check manually below." => "Avtomatik yoxlama söndürüldükdə də aşağıdan əl ilə yoxlaya bilərsiniz.",
        "Why this label" => "Niyə bu etiket",
        "Working..." => "İşlənir...",
        "Yes" => "Bəli",
        "... and {} more" => "... və daha {}",
        "Action: {}" => "Fəaliyyət: {}",
        "Alerts this session: {}" => "Bu sessiyada xəbərdarlıqlar: {}",
        "Attributes: {}" => "Atributlar: {}",
        "BLOCKED" => "BLOKLANDI",
        "Company: {}" => "Şirkət: {}",
        "Could not check for updates: {}" => "Yeniləmələr yoxlana bilmədi: {}",
        "Created: {}   Modified: {}" => "Yaradıldı: {}   Dəyişdirildi: {}",
        "Delete failed" => "Silmə alınmadı",
        "Delete selected ({})" => "Seçilmişləri sil ({})",
        "Deleted quarantined copy of {}" => "{} karantin nüsxəsi silindi",
        "Description: {}" => "Təsvir: {}",
        "Do you want to download and install the update now? PUSA installs over this copy; your settings, quarantine and backups are kept." => "Yeniləməni indi endirib quraşdırmaq istəyirsiniz? PUSA bu nüsxənin üzərinə quraşdırılır; parametrləriniz, karantininiz və ehtiyat nüsxələriniz saxlanılır.",
        "Download & install updates this copy in place; no need to uninstall the old version first. Settings and backups are kept." => "Bu nüsxəni yerində yeniləmək üçün endirib quraşdırın; köhnə versiyanı əvvəlcə silmək lazım deyil. Parametrlər və ehtiyat nüsxələri saxlanılır.",
        "Download the new setup and install it over this copy. Your settings and captured backups are kept." => "Yeni quraşdırıcını endirin və bu nüsxənin üzərinə quraşdırın. Parametrləriniz və çəkilmiş ehtiyat nüsxələriniz saxlanılır.",
        "Downloading PUSA {}..." => "PUSA {} endirilir...",
        "Explain this file in detail. PUSA asks for your permission before running the detailed inspection." => "Bu faylı ətraflı izah et. PUSA ətraflı yoxlamanı aparmazdan əvvəl sizdən icazə istəyir.",
        "Imported functions ({})" => "İdxal olunan funksiyalar ({})",
        "Inspecting {}..." => "{} yoxlanılır...",
        "Inspection only reads the file. PUSA did not execute or modify it." => "Yoxlama yalnız faylı oxuyur. PUSA onu icra etmədi və dəyişdirmədi.",
        "Inspection runs only because you allow it. It does not execute or modify the file and does not send any data anywhere." => "Yoxlama yalnız sizin icazənizlə aparılır. O, faylı nə icra edir, nə də dəyişdirir və heç bir məlumatı heç yerə göndərmir.",
        "Installed version: v{}" => "Quraşdırılmış versiya: v{}",
        "Monitoring is active. No suspicious behaviour detected in this session." => "Monitorinq aktivdir. Bu sessiyada şübhəli davranış aşkarlanmadı.",
        "Move the selected files into the quarantine folder. Quarantine is reversible." => "Seçilmiş faylları karantin qovluğuna köçür. Karantin geri qaytarıla bilər.",
        "No" => "Xeyr",
        "No scannable folders were found. Use Scan folder to pick a location." => "Skan edilə bilən qovluq tapılmadı. Yer seçmək üçün «Qovluğu skan et...» düyməsindən istifadə edin.",
        "No suspicious files detected yet. Run a Quick scan, or choose a folder to analyse." => "Hələ şübhəli fayl aşkarlanmayıb. Sürətli skan aparın və ya təhlil üçün qovluq seçin.",
        "None" => "Yoxdur",
        "Nothing to scan" => "Skan ediləcək heç nə yoxdur",
        "Original path: {}\nQuarantined: {}\nFingerprint: {}\nIndicators:\n- {}" => "İlkin yol: {}\nKarantinə alındı: {}\nBarmaq izi: {}\nGöstəricilər:\n- {}",
        "PUSA {} is available (installed: v{})." => "PUSA {} mövcuddur (quraşdırılıb: v{}).",
        "PUSA {} is available." => "PUSA {} mövcuddur.",
        "PUSA {} is available. You have v{}." => "PUSA {} mövcuddur. Sizdə v{} var.",
        "Permanent deletion cannot be undone. Use Quarantine instead if you are not sure. Files that are in use are scheduled for deletion at the next Windows restart." => "Həmişəlik silmə geri qaytarıla bilməz. Əmin deyilsinizsə, karantindən istifadə edin. İstifadədə olan fayllar növbəti Windows yenidən başlatmasında silinmək üçün planlaşdırılır.",
        "Permanently delete the selected files. Locked files are scheduled for deletion at the next restart." => "Seçilmiş faylları həmişəlik sil. Kilidli fayllar növbəti yenidən başlatmada silinmək üçün planlaşdırılır.",
        "Permanently delete this file (asks for confirmation)." => "Bu faylı həmişəlik sil (təsdiq istənilir).",
        "Product: {}" => "Məhsul: {}",
        "Quarantine ({})" => "Karantin ({})",
        "Quarantine failed" => "Karantinə alma alınmadı",
        "Quarantine list refreshed." => "Karantin siyahısı yeniləndi.",
        "Quarantined files are stored with a .quarantine extension and are never executed." => "Karantinə alınmış fayllar .quarantine uzantısı ilə saxlanılır və heç vaxt icra olunmur.",
        "Quarantined {}" => "{} karantinə alındı",
        "Real-time alerts ({})" => "Real vaxt xəbərdarlıqları ({})",
        "Real-time protection is off. Turn it on to monitor processes, injected modules and startup changes." => "Real vaxtda qorunma söndürülüb. Prosesləri, inyeksiya olunmuş modulları və avtostart dəyişikliklərini izləmək üçün onu aktivləşdirin.",
        "Real-time protection turned off." => "Real vaxtda qorunma söndürüldü.",
        "Restore failed" => "Bərpa alınmadı",
        "Restored {}" => "{} bərpa edildi",
        "Scan Downloads, Desktop, Documents, Temp, per-user programs and Startup folders with offline heuristics. Nothing is uploaded." => "Downloads, Desktop, Documents, Temp, istifadəçi proqramları və Startup qovluqlarını oflayn evristika ilə skan edir. Heç nə göndərilmir.",
        "Scan results ({})" => "Skan nəticələri ({})",
        "Scanning Windows autostart entries..." => "Windows avtostart qeydləri skan edilir...",
        "Scanning registry keys, AppData and services..." => "Registry açarları, AppData və xidmətlər skan edilir...",
        "Scanning {} location(s)..." => "{} yer skan edilir...",
        "Scanning... suspicious files will appear here as they are found." => "Skan edilir... şübhəli fayllar tapıldıqca burada görünəcək.",
        "Signature: {}" => "İmza: {}",
        "Source: {}" => "Mənbə: {}",
        "Stopping scan..." => "Skan dayandırılır...",
        "This cannot be undone. The file will not be restored." => "Bu geri qaytarıla bilməz. Fayl bərpa olunmayacaq.",
        "This permanently removes {} file(s):" => "Bu, {} faylı həmişəlik silir:",
        "Type: {}   Size: {} ({} bytes)" => "Növ: {}   Ölçü: {} ({} bayt)",
        "Version: {}" => "Versiya: {}",
        "When a newer release is found at startup, PUSA asks whether to download and install it now. Nothing is installed without your confirmation." => "Başlanğıcda daha yeni buraxılış tapılanda PUSA onu indi endirib quraşdırmaq istəyib-istəmədiyinizi soruşur. Sizin təsdiqiniz olmadan heç nə quraşdırılmır.",
        "Windows-owned location: {}" => "Windows-a aid yer: {}",
        "no access flags" => "giriş bayrağı yoxdur",
        "{}\n{} bytes · {}\nFingerprint: {}\n\nIndicators:\n- {}" => "{}\n{} bayt · {}\nBarmaq izi: {}\n\nGöstəricilər:\n- {}",
        "{} (original path: {})" => "{} (ilkin yol: {})",
        "{} file(s) scanned" => "{} fayl skan edildi",
        "{} finding(s) · {} high risk · {} quarantined" => "{} tapıntı · {} yüksək risk · {} karantinə alınıb",
        "{} pts" => "{} bal",
        "{} · {}" => "{} · {}",
        "WARNING: cannot register .psbu files: {}" => "XƏBƏRDARLIQ: .psbu fayllarını qeydə almaq alınmadı: {}",
        "Ignoring startup file {}: only .psbu backups open in PUSA." => "Başlanğıc faylı nəzərə alınmır {}: PUSA-da yalnız .psbu ehtiyat nüsxələri açılır.",
        "ERROR: {}" => "XƏTA: {}",
        "DONE: {}" => "HAZIR: {}",
        "Scanned {} autostart entries: {} Windows component(s), {} possibly malicious, {} with malicious indicators." => "{} avtostart qeydi skan edildi: {} Windows komponenti, {} şübhəli ola bilər, {} zərərli göstəricili.",
        "Real-time protection enabled: monitoring processes, core Windows modules and startup entries." => "Real vaxtda qorunma aktivləşdirildi: proseslər, əsas Windows modulları və avtostart qeydləri izlənir.",
        "==== Protection scan started: {} location(s) ====" => "==== Təhlükəsizlik skanı başladı: {} yer ====",
        "Scanning: {}" => "Skan edilir: {}",
        "Manually selected for quarantine by the user." => "İstifadəçi tərəfindən əl ilə karantin üçün seçilib.",
        "QUARANTINED: {} (id {}, score {})" => "KARANTİNƏ ALINDI: {} (id {}, bal {})",
        "PERMANENTLY REMOVED: {} ({})" => "HƏMİŞƏLİK SİLİNDİ: {} ({})",
        "deleted" => "silindi",
        "was in use and has been scheduled for deletion at the next restart" => "istifadə olunurdu və növbəti yenidən başlatmada silinmək üçün planlaşdırıldı",
        "{} {}" => "{} {}",
        "RESTORED FROM QUARANTINE: {} -> {}" => "KARANTİNDƏN BƏRPA EDİLDİ: {} -> {}",
        "DELETED QUARANTINED COPY: {} ({})" => "KARANTİN NÜSXƏSİ SİLİNDİ: {} ({})",
        "Cleaning {} leftover item(s)..." => "{} qalıq element təmizlənir...",
        "==== Cleanup started: {} leftover item(s) ====" => "==== Təmizlik başladı: {} qalıq element ====",
        "Loaded {} application(s): {} installed, {} system component(s)." => "{} tətbiq yükləndi: {} quraşdırılmış, {} sistem komponenti.",
        "Error" => "Xəta",
        "Choose a valid setup file first." => "Əvvəlcə düzgün quraşdırıcı faylı seçin.",
        "==== Repack job started ====" => "==== Yenidən paketləmə işi başladı ====",
        "Repack failed" => "Yenidən paketləmə alınmadı",
        "Select an installed application first." => "Əvvəlcə quraşdırılmış tətbiq seçin.",
        "==== Capture job started: {} ====" => "==== Çəkmə işi başladı: {} ====",
        "Capture failed" => "Çəkmə alınmadı",
        "User allowed detailed inspection: {}" => "İstifadəçi ətraflı yoxlamaya icazə verdi: {}",
        "  {}  raw {} bytes  entropy {}  [{}]" => "  {}  xam {} bayt  entropiya {}  [{}]",
        "Pick the PickMeApp-packed setup file" => "PickMeApp ilə paketlənmiş quraşdırıcı faylını seçin",
        "PickMeApp setup" => "PickMeApp quraşdırıcısı",
        "Executable" => "İcra faylı",
        "All files" => "Bütün fayllar",
        "name or publisher" => "ad və ya nəşrçi",
        "Showing all applications ({} total)." => "Bütün tətbiqlər göstərilir (cəmi {}).",
        "Showing {} installed application(s) ({} total)." => "{} quraşdırılmış tətbiq göstərilir (cəmi {}).",
        "Publisher: {}\nLocation: {}" => "Nəşrçi: {}\nYer: {}",
        "{} selected" => "{} seçildi",
        "All {} installed applications will be included." => "Bütün {} quraşdırılmış tətbiq daxil ediləcək.",
        "Save the PUSA backup file" => "PUSA ehtiyat nüsxəsi faylını yadda saxlayın",
        "PUSA backup" => "PUSA ehtiyat nüsxəsi",
        "drag & drop a .psbu here" => ".psbu faylını buraya sürükləyib buraxın",
        "Backup created: {}" => "Ehtiyat nüsxəsi yaradıldı: {}",
        "{} leftover(s)  ·  {} selected" => "{} qalıq  ·  {} seçildi",
        "Installed apps" => "Quraşdırılmış tətbiqlər",
        "All" => "Hamısı",
        "filter by name, key or folder" => "ad, açar və ya qovluğa görə süzgəc",
        "Windows autoruns" => "Windows avtostartları",
        "name, command, task, service or risk" => "ad, əmr, tapşırıq, xidmət və ya risk",
        "{} entries  ·  {} Windows components  ·  {} possibly malicious  ·  {} malicious indicators" => "{} qeyd  ·  {} Windows komponenti  ·  {} şübhəli ola bilər  ·  {} zərərli göstərici",
        "{}\nTechnical name: {}" => "{}\nTexniki ad: {}",
        "  ·  disabled" => "  ·  söndürülüb",
        "Technical name: {}" => "Texniki ad: {}",
        "- disabled" => "- söndürülüb",
        "These labels come from local rules (file location, command patterns and Windows system paths). They cannot prove a file is malicious or safe; check the publisher and digital signature, or scan the file with Microsoft Defender, before deleting anything." => "Bu etiketlər yerli qaydalardan gəlir (fayl yeri, əmr nümunələri və Windows sistem yolları). Onlar faylın zərərli və ya təhlükəsiz olduğunu sübut edə bilməz; hər hansı faylı silməzdən əvvəl nəşrçini və rəqəmsal imzanı yoxlayın və ya Microsoft Defender ilə skan edin.",
        "This permanently deletes {} registry key(s), {} AppData folder(s) and {} service(s)." => "Bu, {} registry açarını, {} AppData qovluğunu və {} xidməti həmişəlik silir.",
        "Close the affected applications first. Items that cannot be removed are reported in the log." => "Əvvəlcə təsirlənən tətbiqləri bağlayın. Silinə bilməyən elementlər hesabatda göstərilir.",
        "Only entries marked Leftover can be deleted. Installed and protected entries are ignored." => "Yalnız Qalıq kimi işarələnmiş qeydlər silinə bilər. Quraşdırılmış və qorunan qeydlər nəzərə alınmır.",
        "Backup" => "Ehtiyat nüsxəsi",
        "Select at least one application to back up." => "Ehtiyat nüsxəsi üçün ən azı bir tətbiq seçin.",
        "Choose an output file for the backup." => "Ehtiyat nüsxəsi üçün çıxış faylı seçin.",
        "A backup named {} already exists; saving this one as {}." => "{} adlı ehtiyat nüsxəsi artıq mövcuddur; bu nüsxə {} kimi saxlanılır.",
        "==== Backup started: {} application(s) ====" => "==== Ehtiyat nüsxəsi başladı: {} tətbiq ====",
        "Choose a PUSA backup file" => "PUSA ehtiyat nüsxəsi faylını seçin",
        "{} application(s) in this backup." => "Bu ehtiyat nüsxəsində {} tətbiq var.",
        "Opened backup {}: {} application(s)." => "Ehtiyat nüsxəsi açıldı {}: {} tətbiq.",
        "ERROR reading backup: {}" => "Ehtiyat nüsxəsini oxuma xətası: {}",
        "Cannot read backup" => "Ehtiyat nüsxəsini oxumaq alınmadı",
        "Choose a valid backup file first." => "Əvvəlcə düzgün ehtiyat nüsxəsi faylı seçin.",
        "Select at least one application to install." => "Quraşdırmaq üçün ən azı bir tətbiq seçin.",
        "==== Restore started: {} application(s) ====" => "==== Bərpa başladı: {} tətbiq ====",
        "Error listing applications" => "Tətbiqlərin siyahılanması xətası",
        "Backup failed" => "Ehtiyat nüsxəsi alınmadı",
        "{} leftover(s): {} registry key(s), {} AppData folder(s), {} service(s)." => "{} qalıq: {} registry açarı, {} AppData qovluğu, {} xidmət.",
        "Scanned registry, AppData and services: {} leftover(s), {} installed item(s) kept." => "Registry, AppData və xidmətlər skan edildi: {} qalıq, {} quraşdırılmış element saxlanıldı.",
        "ERROR scanning registry, AppData and services: {}" => "Registry, AppData və xidmətlər skanı xətası: {}",
        "Registry, AppData & services scan failed" => "Registry, AppData və xidmətlər skanı alınmadı",
        "Removed {} item(s): {} registry key(s), {} AppData folder(s), {} service(s){}." => "{} element silindi: {} registry açarı, {} AppData qovluğu, {} xidmət{}.",
        "; {} could not be removed" => "; {} silinə bilmədi",
        "{} autostart entries found." => "{} avtostart qeydi tapıldı.",
        "ERROR scanning autoruns: {}" => "Avtostartların skanı xətası: {}",
        "Autoruns scan failed" => "Avtostartların skanı alınmadı",
        "Scan stopped after {} file(s): {} suspicious item(s), {} high risk." => "Skan {} fayldan sonra dayandırıldı: {} şübhəli element, {} yüksək risk.",
        "Scan complete: {} file(s) examined, {} suspicious item(s), {} high risk." => "Skan tamamlandı: {} fayl yoxlanıldı, {} şübhəli element, {} yüksək risk.",
        "Inspection finished: {}." => "Yoxlama tamamlandı: {}.",
        "Inspection report for {}: {}" => "{} üçün yoxlama hesabatı: {}",
        "ERROR: inspection failed for {}: {}" => "XƏTA: {} yoxlanılarkən alınmadı: {}",
        "Inspection failed" => "Yoxlama alınmadı",
        "Ignored a dropped file: only .psbu backups open in PUSA." => "Atılan fayl nəzərə alınmadı: PUSA-da yalnız .psbu ehtiyat nüsxələri açılır.",
        "Installed" => "Quraşdırılıb",
        "Leftover" => "Qalıq",
        "Protected" => "Qorunur",
        "Registry" => "Registry",
        "Service" => "Xidmət",
        "Windows component" => "Windows komponenti",
        "Likely safe" => "Çox güman təhlükəsiz",
        "Possibly malicious" => "Şübhəli ola bilər",
        "Malicious indicators" => "Zərərli göstəricilər",
        "This file ships with Windows. Leave the entry alone unless Windows itself is malfunctioning." => "Bu fayl Windows ilə birlikdə gəlir. Windows-un özü nasaz işləmirsə, qeydə toxunmayın.",
        "No suspicious pattern was found. Keep it if you recognise the application; disabling a working entry is usually unnecessary." => "Şübhəli nümunə tapılmadı. Tətbiqi tanıyırsınızsa, saxlayın; işləyən qeydi söndürmək adətən lazım deyil.",
        "Check the publisher, the file location and the command. If you do not recognise it, disable the entry from its own settings, Task Scheduler or Services. Do not delete the file first." => "Nəşrçini, faylın yerini və əmri yoxlayın. Tanımırsınızsa, qeydi öz parametrlərindən, Task Scheduler-dən və ya Services-dən söndürün. Əvvəlcə faylı silməyin.",
        "Treat this entry as suspicious. Do not run the file. Scan it with Microsoft Defender and check its digital signature and publisher before doing anything else." => "Bu qeydə şübhəli kimi yanaşın. Faylı işə salmayın. Başqa bir şey etməzdən əvvəl onu Microsoft Defender ilə skan edin, rəqəmsal imzasını və nəşrçisini yoxlayın.",
        "Windows runs this command once when the user signs in, then removes the RunOnce value. It is normally used to finish an installation." => "Windows istifadəçi daxil olduqda bu əmri bir dəfə işlədir, sonra RunOnce dəyərini silir. Adətən quraşdırmanı tamamlamaq üçün istifadə olunur.",
        "Windows runs this command every time the user signs in. It stays in the registry until an application or the user removes it." => "Windows istifadəçi hər daxil olduqda bu əmri işlədir. Tətbiq və ya istifadəçi onu silənə qədər registry-də qalır.",
        "Windows opens every program, shortcut or script in this Startup folder when the user signs in. Anything placed here runs without a separate confirmation prompt." => "Windows istifadəçi daxil olduqda bu Startup qovluğundakı hər proqramı, qısayolu və ya skripti açır. Buraya yerləşdirilən hər şey ayrıca təsdiq sorğusu olmadan işə düşür.",
        "Task Scheduler runs this command when the task's trigger fires: at sign-in, on a schedule, after a system event, or when the machine is idle." => "Task Scheduler tapşırığın tətikləyicisi işə düşəndə bu əmri icra edir: daxil olarkən, cədvəl üzrə, sistem hadisəsindən sonra və ya maşın boşdayanarkən.",
        "The Windows Service Control Manager starts this background service automatically at boot. Services usually have no window and can run with SYSTEM privileges." => "Windows Service Control Manager bu fon xidmətini başlanğıcda avtomatik başladır. Xidmətlərin adətən pəncərəsi olmur və SYSTEM imtiyazları ilə işləyə bilər.",
        "Windows loads this kernel driver at boot. Drivers run with high privileges and can affect every process on the machine." => "Windows başlanğıcda bu kernel sürücüsünü yükləyir. Sürücülər yüksək imtiyazlarla işləyir və maşındakı hər prosesə təsir edə bilər.",
        "Windows or an application starts this item automatically." => "Windows və ya tətbiq bu elementi avtomatik başladır.",
        "Code injection" => "Kod inyeksiyası",
        "Keylogger / hook" => "Keylogger / qarmaq",
        "Suspicious process" => "Şübhəli proses",
        "Startup change" => "Avtostart dəyişikliyi",
        "LOW" => "AŞAĞI",
        "MEDIUM" => "Belə də",
        "HIGH" => "YÜKSƏK",
        "Disconnect this PC from the internet (Wi-Fi and cable) so malware cannot download more payloads, receive commands or send stolen data." => "Bu kompüteri internetdən ayırın (Wi-Fi və kabel) ki, zərərli proqram əlavə yüklər endirə, əmr ala və oğurlanmış məlumat göndərə bilməsin.",
        "Quarantine or delete every High-risk finding on the Protection tab. Quarantine is reversible; Delete removes the file permanently. Files in use are scheduled for deletion at the next restart." => "Təhlükəsizlik tabındakı bütün Yüksək riskli tapıntıları karantinə alın və ya silin. Karantin geri qaytarıla bilər; Sil faylı həmişəlik silir. İstifadədə olan fayllar növbəti yenidən başlatmada silinmək üçün planlaşdırılır.",
        "Restart Windows, then run a Quick scan again. A file scheduled for deletion disappears at boot; if a finding comes back, something is recreating it, so also remove the matching entry on the Autoruns tab." => "Windows-u yenidən başladın və Sürətli skanı təkrar aparın. Silinmək üçün planlaşdırılmış fayl açılışda yox olur; tapıntı yenidən görünürsə, onu nəsə yenidən yaradır, ona görə də Avtostartlar tabındakı uyğun qeydi də silin.",
        "Review the Autoruns tab (Run/RunOnce, Startup folder, scheduled tasks, services) and remove entries you did not create. Real-time alerts with automatic blocking already remove the source when possible." => "Avtostartlar tabını (Run/RunOnce, Startup qovluğu, planlaşdırılmış tapşırıqlar, xidmətlər) nəzərdən keçirin və özünüz yaratmadığınız qeydləri silin. Avtomatik bloklamalı real vaxt xəbərdarlıqları mümkün olduqda mənbəyi artıq silir.",
        "Run a full scan with Microsoft Defender (Windows Security > Virus & threat protection > Scan options > Full scan). PUSA complements Defender with local heuristics; it does not replace it." => "Microsoft Defender ilə tam skan aparın (Windows Security > Virus & threat protection > Scan options > Full scan). PUSA Defender-i yerli evristika ilə tamamlayır, onu əvəz etmir.",
        "If a file cannot be deleted or keeps coming back, restart in Safe Mode (Settings > System > Recovery > Restart now > Troubleshoot > Advanced options > Startup Settings > Restart > press 4 or 5), delete the file manually from its folder, then start Windows normally and rescan." => "Fayl silinmirsə və ya təkrar-təkrar qayıdırsa, Safe Mode-da yenidən başladın (Settings > System > Recovery > Restart now > Troubleshoot > Advanced options > Startup Settings > Restart > 4 və ya 5-i basın), faylı öz qovluğundan əl ilə silin, sonra Windows-u normal başladın və təkrar skan edin.",
        "After cleaning, change the passwords of important accounts (email, bank, social media) from another trusted device, because keyloggers and stealers may have captured credentials." => "Təmizlədikdən sonra vacib hesabların (e-poçt, bank, sosial şəbəkələr) şifrələrini başqa etibarlı cihazdan dəyişin, çünki keyloggerlər və oğrulayıcılar giriş məlumatlarını ələ keçirmiş ola bilər.",
        "Scan removable drives and check that no unknown programs were installed in Settings > Apps. If personal data was exposed, contact your bank or employer as appropriate." => "Çıxarıla bilən diskləri skan edin və Settings > Apps bölməsində tanımadığınız proqramların quraşdırılmadığını yoxlayın. Şəxsi məlumatlar aşkara çıxıbsa, vəziyyətdən asılı olaraq bankınızla və ya işəgötürəninizlə əlaqə saxlayın.",
        "No file location found for {}" => "{} üçün fayl yeri tapılmadı",
        "Cannot locate the running PUSA executable: {}" => "İşləyən PUSA icra faylını tapmaq alınmadı: {}",
        "Cannot determine the PUSA install folder" => "PUSA quraşdırma qovluğunu müəyyən etmək alınmadı",
        "Cannot start {}: {}" => "{} başladıla bilmədi: {}",
        "execute" => "icra",
        "read" => "oxu",
        "write" => "yaz",
        "Publisher: {}\nPackage: {}\nProduct ID: {}" => "Nəşrçi: {}\nPaket: {}\nMəhsul ID: {}",
        "resolved when capturing" => "çəkmə zamanı müəyyən edilir",
        "Microsoft Store app: the setup installs it from Microsoft Store and restores the captured user data and registry settings." => "Microsoft Store tətbiqi: quraşdırıcı onu Microsoft Store-dan quraşdırır və çəkilmiş istifadəçi məlumatlarını və registry parametrlərini bərpa edir.",
        "Captures the package data under %LOCALAPPDATA%\\Packages; caches and temporary files are skipped." => "%LOCALAPPDATA%\\Packages altındakı paket məlumatlarını çəkir; keşlər və müvəqqəti fayllar daxil edilmir.",
        "Per-user (Microsoft Store packages are installed for the current user)" => "Yalnız bu istifadəçi (Microsoft Store paketləri cari istifadəçi üçün quraşdırılır)",
        _ => en,
    }
}

/// Translate a sentence template used by the guided tour and longer help
/// text. Unknown templates stay in English.
pub fn tr_template(en: &'static str) -> &'static str {
    if active() == Lang::English {
        return en;
    }
    match en {
        "Alerts show what the monitor detected while PUSA was running. BLOCKED means the source was stopped, quarantined, scheduled for deletion on restart, or removed from startup." => "Xəbərdarlıqlar PUSA işləyərkən monitorun nə aşkar etdiyini göstərir. BLOCKED mənbənin dayandırıldığını, karantinə alındığını, yenidən başlatmada silinmək üçün planlaşdırıldığını və ya avtostartdan silindiyini bildirir.",
        "Backing up {} application(s)..." => "{} tətbiqin ehtiyat nüsxəsi yaradılır...",
        "Backup created: {} ({} application(s), {})" => "Ehtiyat nüsxəsi yaradıldı: {} ({} tətbiq, {})",
        "PUSA is not sure whether this scheduled task belongs to {}." => "PUSA bu planlaşdırılmış tapşırığın {} tətbiqinə aid olub-olmadığına əmin deyil.",
        "Cancellation requested. Stopping {} external process(es)..." => "Ləğv tələb olundu. {} xarici proses dayandırılır...",
        "Cancelling... stopped {} process(es)." => "Ləğv edilir... {} proses dayandırıldı.",
        "Cancellation requested. No external processes were running." => "Ləğv tələb olundu. Xarici proses işləmirdi.",
        "Clean all leftovers ({})" => "Bütün qalıqları təmizlə ({})",
        "Clean selected leftovers ({})" => "Seçilmiş qalıqları təmizlə ({})",
        "Create backup ({} applications)" => "Ehtiyat nüsxəsi yarat ({} tətbiq)",
        "Create backup ({} selected)" => "Ehtiyat nüsxəsi yarat ({} seçilmiş)",
        "Install selected apps ({})" => "Seçilmiş tətbiqləri quraşdır ({})",
        "Adding {} to the backup file" => "{} ehtiyat nüsxəsi faylına əlavə olunur",
        "Installing {} application(s)..." => "{} tətbiq quraşdırılır...",
        "Installing {}..." => "{} quraşdırılır...",
        "Quarantine selected ({})" => "Seçilmişləri karantinə al ({})",
        "Stopped process: {} (PID {})" => "Dayandırılan proses: {} (PID {})",
        "Audit registry keys, AppData folders and Windows services that belong to installed applications and to programs you already uninstalled. Windows and driver entries are protected and cannot be cleaned." => "Quraşdırılmış tətbiqlərə və artıq sildiyiniz proqramlara aid registry açarlarını, AppData qovluqlarını və Windows xidmətlərini yoxlayın. Windows və sürücü qeydləri qorunur və təmizlənə bilməz.",
        "Choose a theme. The change is applied immediately and remembered for the next launch." => "Mövzu seçin. Dəyişiklik dərhal tətbiq olunur və növbəti açılış üçün yadda saxlanılır.",
        "Empties only the log panel for the current tab. The log file on disk keeps its full history." => "Yalnız cari tabın hesabat panelini boşaldır. Diskdəki hesabat faylı bütün tarixçəni saxlayır.",
        "Each tab has its own log. Switching tabs shows the selected tab's saved log again without clearing the other tabs. Background progress bars and errors appear here, and you can drag the panel's top edge to resize it." => "Hər tabın öz hesabatı var. Tab dəyişdirildikdə seçilmiş tabın saxlanmış hesabatı yenidən göstərilir, digər tabların hesabatı silinmir. Fon proseslərinin gedişatı və xətalar burada görünür, panelin yuxarı kənarını sürükləyərək ölçüsünü dəyişə bilərsiniz.",
        "Lists Run/RunOnce keys, Startup folders, scheduled tasks, services and drivers, and marks entries with suspicious indicators. Click a row for details and removal guidance." => "Run/RunOnce açarlarını, Startup qovluqlarını, planlaşdırılmış tapşırıqları, xidmətləri və sürücüləri siyahıya alır, şübhəli göstəriciləri olan qeydləri işarələyir. Təfərrüatlar və silmə təlimatı üçün sətrə klikləyin.",
        "Offline malware protection. Quick scan uses heuristics on files (packing, entropy, suspicious imports, scripts, keylogger APIs). Real-time protection monitors processes, core Windows modules and startup entries, and can block and quarantine threats automatically. Findings can be quarantined or deleted, with step-by-step remediation guidance below." => "Oflayn zərərli proqram qorunması. Sürətli skan fayllarda evristikadan istifadə edir (paketləmə, entropiya, şübhəli importlar, skriptlər, keylogger API-ləri). Real vaxtda qorunma prosesləri, əsas Windows modullarını və avtostart qeydlərini izləyir, təhdidləri avtomatik bloklaya və karantinə ala bilər. Tapıntılar karantinə alına və ya silinə bilər, aşağıda addım-addım təmizləmə təlimatı var.",
        "Open a .psbu backup made on this or another PC (or drop it on the window) and install the selected applications, AppData folders and registry keys." => "Bu və ya başqa kompüterdə yaradılmış .psbu ehtiyat nüsxəsini açın (və ya pəncərəyə sürükləyin) və seçilmiş tətbiqləri, AppData qovluqlarını və registry açarlarını quraşdırın.",
        "PUSA can check GitHub automatically at startup and ask whether to update. You can also check manually here at any time; settings and backups are kept during an in-place update." => "PUSA başlanğıcda GitHub-u avtomatik yoxlaya və yenilənmə barədə soruşa bilər. İstənilən vaxt buradan əl ilə də yoxlaya bilərsiniz; yerində yeniləmə zamanı parametrlər və ehtiyat nüsxələri saxlanılır.",
        "Quarantine keeps a suspicious file safely with its original path and indicators. Restore puts it back; Delete permanently removes the stored copy. Quarantined files are never executed." => "Karantin şübhəli faylı ilkin yolu və göstəriciləri ilə təhlükəsiz saxlayır. Bərpa et onu yerinə qaytarır; Həmişəlik sil saxlanılan nüsxəni birdəfəlik silir. Karantindəki fayllar heç vaxt icra olunmur.",
        "Reorder tabs with the arrows, hide tabs with Show, and optionally order tabs by how often you press their main action. Usage counts apply from the next launch so tabs never move while you work. Reset restores the default order with Capture & Back up first and UnpackPMA last." => "Tabları oxlarla sıralayın, Show ilə gizlədin və istəsəniz əsas əməliyyatın basılma tezliyinə görə düzün. İstifadə sayı növbəti açılışdan tətbiq olunur ki, iş zamanı tablar tərpənməsin. Reset standart sıranı bərpa edir: əvvəldə Capture & Back up, sonda UnpackPMA.",
        "Rescans the data shown on the current tab and clears its selection. On Protection it reloads the quarantine list." => "Cari tabda göstərilən məlumatı yenidən skan edir və seçimi təmizləyir. Təhlükəsizlik tabında karantin siyahısını yeniləyir.",
        "Run the same heuristic analysis on any folder or drive you choose." => "Seçdiyiniz istənilən qovluq və ya diskdə eyni evristik analizi aparın.",
        "Scans Downloads, Desktop, Documents, Temp, per-user programs and Startup folders with offline heuristics. Nothing is uploaded." => "Downloads, Desktop, Documents, Temp, istifadəçi proqramları və Startup qovluqlarını oflayn evristika ilə skan edir. Heç nə göndərilmir.",
        "Settings holds appearance, performance, tab order, protection, update and hint options. Everything is saved as soon as you change it." => "Tənzimləmələrdə görünüş, sürət, tab sırası, qorunma, yeniləmə və ipucu seçimləri var. Dəyişiklik dərhal yadda saxlanılır.",
        "Step-by-step advice if something was found: disconnect from the internet, quarantine or delete the file, restart and rescan, check startup entries, run a full Microsoft Defender scan, and what to do when a file cannot be deleted." => "Bir şey tapılarsa addım-addım məsləhət: interneti kəs, faylı karantinə al və ya sil, yenidən başlat və təkrar skan et, avtostart qeydlərini yoxla, Microsoft Defender ilə tam skan apar və fayl silinmədikdə nə etməli olduğunu öyrən.",
        "Suspicious files are listed with a severity, score and reasons. Select rows to quarantine (reversible) or delete them (permanent). Hover a file name to read every indicator behind its score." => "Şübhəli fayllar ciddilik dərəcəsi, bal və səbəblərlə göstərilir. Sətirləri seçib karantinə alın (geri qaytarıla bilər) və ya silin (həmişəlik). Balın arxasındakı bütün göstəriciləri oxumaq üçün fayl adının üzərinə gətirin.",
        "The highlighted button performs the main action of the current tab, for example Capture & build setup, Create backup or Quarantine selected. The green status line below it reports the latest result." => "Vurğulanmış düymə cari tabın əsas əməliyyatını yerinə yetirir, məsələn Ehtiyyat nüsxəsini çıxart, Ehtiyat nüsxəsi yarat və ya Seçilmişləri karantinə al. Altındakı yaşıl sətir son nəticəni göstərir.",
        "The workspace changes with the selected tab. Headings stay at the top, lists fill the middle, and the Action column lives in the bottom panel." => "İş sahəsi seçilmiş taba görə dəyişir. Başlıqlar yuxarıda qalır, siyahılar ortanı doldurur, Əməliyyat sütunu isə aşağı paneldədir.",
        "This is the first tab on a fresh install. Pick an installed application and press Capture & build setup to package its files, registry keys and AppData. Switch to Backup to create a .psbu backup of one or more applications." => "Bu, təmiz quraşdırmada ilk tabdır. Quraşdırılmış tətbiqi seçin və onun fayllarını, registry açarlarını və AppData-nı paketləmək üçün Ehtiyyat nüsxəsini çıxart düyməsinə bas. Bir və ya bir neçə tətbiqin .psbu ehtiyat nüsxəsini yaratmaq üçün Ehtiyat nüsxəsi rejiminə keçin.",
        "This strip holds every workspace tab. Click a numbered tab to switch tools; your current tab and its selections are kept while you move around." => "Bu zolaqda bütün iş sahəsi tabları var. Alət dəyişmək üçün nömrəli taba klikləyin; keçid edərkən cari tab və onun seçimləri saxlanılır.",
        "This tab now sits at the end of the strip. Use it to unpack a setup/installer and repack it as a standalone setup." => "Bu tab indi zolağın sonundadır. Quraşdırıcını açmaq və müstəqil quraşdırıcı kimi yenidən paketləmək üçün istifadə edin.",
        "This tour runs only on first launch. Clear Show guided hints to turn hints off, or press Replay guided hints to see it again." => "Bu tur yalnız ilk açılışda işləyir. İpucları söndürmək üçün Show guided hints işarəsini götürün və ya yenidən görmək üçün Replay guided hints düyməsini basın.",
        "Turn animations off on older PCs: screens open instantly and the log updates without the typing effect." => "Köhnə kompüterlərdə animasiyaları söndürün: ekranlar dərhal açılır və hesabat yazma effekti olmadan yenilənir.",
        "Turn real-time protection and automatic blocking on or off. The monitor starts with PUSA when enabled, and only touches suspicious sources outside Windows and Program Files." => "Real vaxtda qorunmanı və avtomatik bloklamanı aktivləşdirin və ya söndürün. Monitor aktiv olduqda PUSA ilə başlayır və yalnız Windows və Program Files xaricindəki şübhəli mənbələrə toxunur.",
        "Watch running processes for core Windows processes launching command or script hosts, suspicious modules loaded into explorer.exe/lsass.exe and similar processes (injection or keylogger hooks), and new Run/RunOnce or Startup-folder entries. Automatic blocking quarantines the source and removes the persistence entry." => "Əsas Windows proseslərinin əmr və ya skript hostlarını başlatmasını, explorer.exe/lsass.exe və bənzər proseslərə yüklənən şübhəli modulları (inyeksiya və ya keylogger qarmaqları) və yeni Run/RunOnce və ya Startup qovluğu qeydlərini izləyir. Avtomatik bloklama mənbəyi karantinə alır və qalıcılıq qeydini silir.",
        _ => tr(en),
    }
}

/// Translate an owned string produced at runtime (autostart kinds, heuristic
/// reasons). Only known literals are substituted; everything else is returned
/// unchanged so technical names stay intact.
pub fn tr_runtime(en: &str) -> String {
    if active() == Lang::English {
        return en.to_string();
    }
    const TABLE: &[(&str, &str)] = &[
        ("Run (HKCU)", "Run (HKCU)"),
        ("Run (HKLM)", "Run (HKLM)"),
        ("RunOnce (HKCU)", "RunOnce (HKCU)"),
        ("RunOnce (HKLM)", "RunOnce (HKLM)"),
        ("Run (HKLM 32-bit)", "Run (HKLM 32-bit)"),
        ("RunOnce (HKLM 32-bit)", "RunOnce (HKLM 32-bit)"),
        ("Startup folder (user)", "Startup qovluğu (istifadəçi)"),
        ("Startup folder (all users)", "Startup qovluğu (bütün istifadəçilər)"),
        ("Scheduled task", "Planlaşdırılmış tapşırıq"),
        ("Service", "Xidmət"),
        ("Driver", "Sürücü"),
        ("The target file is inside a Windows system folder.", "Hədəf fayl Windows sistem qovluğundadır."),
        ("This is a built-in Windows driver with no separate executable path.", "Bu, ayrıca icra faylı yolu olmayan daxili Windows sürücüsüdür."),
        ("The entry launches PowerShell.", "Qeyd PowerShell-i işə salır."),
        ("PowerShell is used to decode or download hidden content. Legitimate startup entries almost never do this.", "PowerShell gizli məzmunu deşifrə etmək və ya endirmək üçün istifadə olunur. Qanuni avtostart qeydləri bunu demək olar ki, heç vaxt etmir."),
        ("PowerShell is started with hidden-window or execution-policy bypass flags.", "PowerShell gizli pəncərə və ya icra siyasətini yan keçmə bayraqları ilə başladılır."),
        ("The command uses a Windows host process that malware often abuses to run scripts or remote content.", "Əmr zərərli proqramların skriptləri və ya uzaq məzmunu işlətmək üçün tez-tez sui-istifadə etdiyi Windows host prosesindən istifadə edir."),
        ("The host process is pointed at a remote or script URL.", "Host prosesi uzaq və ya skript URL-inə yönəldilib."),
        ("The entry runs a Windows script host.", "Qeyd Windows skript hostunu işlədir."),
        ("certutil/bitsadmin are being used from an autostart entry; these tools are commonly abused to download payloads.", "Avtostart qeydindən certutil/bitsadmin istifadə olunur; bu alətlər tez-tez yük endirmək üçün sui-istifadə olunur."),
        ("The entry starts a command shell.", "Qeyd əmr qabığını (command shell) başladır."),
        ("The command contains a network address.", "Əmrdə şəbəkə ünvanı var."),
        ("A network address is combined with a user-writable file or script, which is a common malware pattern.", "Şəbəkə ünvanı istifadəçinin yaza bildiyi fayl və ya skriptlə birləşdirilib; bu, zərərli proqramların adi nümunəsidir."),
        ("The file name uses a double extension (for example .pdf.exe) to disguise an executable.", "Fayl adı icra faylını gizlətmək üçün ikiqat uzantıdan istifadə edir (məsələn, .pdf.exe)."),
        ("The program is stored in Temp, Downloads, Public or the Recycle Bin. Normal applications install under Program Files or a vendor folder.", "Proqram Temp, Downloads, Public və ya Recycle Bin-də saxlanılır. Normal tətbiqlər Program Files və ya istehsalçı qovluğunda quraşdırılır."),
        ("The target is in a user-writable folder and is a script or is missing. Such entries are easy for other programs to replace.", "Hədəf istifadəçinin yaza bildiyi qovluqdadır və ya skriptdir, ya da yoxdur. Bu cür qeydləri başqa proqramlar asanlıqla əvəz edə bilər."),
        ("The target is in a user profile folder. This is normal for per-user apps, but the file is writable by the user.", "Hədəf istifadəçi profili qovluğundadır. Bu, yalnız istifadəçi üçün tətbiqlərdə normaldır, lakin fayl istifadəçinin yazma hüququndadır."),
        ("The entry runs a script rather than a normal installed executable.", "Qeyd normal quraşdırılmış icra faylı əvəzinə skript işlədir."),
        ("The target file could not be found. The entry may be stale, or the command may be hidden behind another interpreter.", "Hədəf fayl tapılmadı. Qeyd köhnəlmiş ola bilər və ya əmr başqa interpretatorun arxasında gizlənə bilər."),
        ("A privileged service, driver or scheduled task points into a user-writable folder.", "İmtiyazlı xidmət, sürücü və ya planlaşdırılmış tapşırıq istifadəçinin yaza bildiyi qovluğa işarə edir."),
        ("The entry name imitates a Windows component, but its file is not in a Windows system folder.", "Qeydin adı Windows komponentini təqlid edir, lakin faylı Windows sistem qovluğunda deyil."),
        ("No suspicious command pattern was found. The file is in a normal program folder or could not be assessed further.", "Şübhəli əmr nümunəsi tapılmadı. Fayl normal proqram qovluğundadır və ya əlavə qiymətləndirmək mümkün olmadı."),
    ];
    for (src, dst) in TABLE {
        if en == *src {
            return (*dst).to_string();
        }
    }
    en.to_string()
}

/// Severity prefix recognised in the log panel. Both English and localised
/// prefixes are matched so a translated error still gets the error colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warning,
}

pub fn log_level(line: &str) -> Option<LogLevel> {
    if line.contains("ERROR") || line.contains("XƏTA") {
        Some(LogLevel::Error)
    } else if line.contains("WARNING") || line.contains("XƏBƏRDARLIQ") {
        Some(LogLevel::Warning)
    } else {
        None
    }
}

/// Translate a string generated at runtime by a worker module (heuristic
/// reasons, alert details, status and error messages). Only known text is
/// localised; everything else passes through unchanged so paths, names and
/// technical identifiers stay intact.
pub fn tr_generated(text: &str) -> String {
    if active() == Lang::English {
        return text.to_string();
    }
    if let Some(found) = generated_exact(text) {
        return found.to_string();
    }
    if let Some(found) = generated_pattern(text) {
        return found;
    }
    tr_runtime(text)
}

fn generated_exact(en: &str) -> Option<&'static str> {
    Some(match en {
        // Protection: heuristic reasons.
        "Uses a double extension (for example .pdf.exe) to disguise an executable as a document." => {
            "İcra faylını sənəd kimi göstərmək üçün ikiqat uzantıdan istifadə edir (məsələn, .pdf.exe)."
        }
        "The file has the Hidden or System attribute set." => {
            "Faylda Gizli və ya Sistem atributu aktivdir."
        }
        "The file name uses a lure word or a random-looking pattern often seen in malware droppers." => {
            "Fayl adı zərərli proqram yayıcılarında tez-tez rast gəlinən cəlbedici söz və ya təsadüfi görünən nümunədən istifadə edir."
        }
        "The MZ/PE header is malformed or truncated, which can indicate tampering." => {
            "MZ/PE başlığı pozulub və ya kəsilib; bu, faylda müdaxilə olduğunu göstərə bilər."
        }
        "The file has an executable extension but no valid Windows executable header; it may be a renamed script or a corrupted dropper." => {
            "Faylın icra olunan uzantısı var, lakin düzgün Windows icra başlığı yoxdur; adı dəyişdirilmiş skript və ya zədələnmiş yayıcı ola bilər."
        }
        "The script contains long obfuscated or base64-like data that hides its real behaviour." => {
            "Skript əsl davranışını gizlədən uzun çaşdırılmış və ya base64-ə bənzər məlumat ehtiva edir."
        }
        "A script with malicious behaviour is placed in an auto-run or download folder." => {
            "Zərərli davranışlı skript avtomatik işə düşən və ya endirmə qovluğunda yerləşdirilib."
        }
        "Contains an encoded or base64 PowerShell command, a common way to hide malicious instructions." => {
            "Kodlanmış və ya base64 PowerShell əmri ehtiva edir; bu, zərərli təlimatları gizlətməyin adi üsuludur."
        }
        "Downloads or decodes remote content, a typical malware staging step." => {
            "Uzaq məzmunu endirir və ya deşifrə edir; bu, zərərli proqramların tipik hazırlıq addımıdır."
        }
        "Executes dynamically built code (Invoke-Expression / IEX)." => {
            "Dinamik qurulan kodu icra edir (Invoke-Expression / IEX)."
        }
        "Tries to disable Windows Defender, real-time protection or the firewall." => {
            "Windows Defender-i, real vaxt qorunmasını və ya firewall-u söndürməyə çalışır."
        }
        "Deletes shadow copies or boot recovery data, a classic ransomware behaviour." => {
            "Kölgə nüsxələrini və ya önyükləmə bərpa məlumatlarını silir; bu, fidye proqramlarının klassik davranışıdır."
        }
        "Adds or changes an autostart (persistence) entry." => {
            "Avtostart (qalıcılıq) qeydi əlavə edir və ya dəyişdirir."
        }
        "Runs PowerShell with hidden-window or execution-policy bypass flags." => {
            "PowerShell-i gizli pəncərə və ya icra siyasətini yan keçmə bayraqları ilə işlədir."
        }
        "Uses keyboard-hook or key-state APIs associated with keyloggers." => {
            "Keylogger-lərlə əlaqəli klaviatura qarmağı və ya klaviatura vəziyyəti API-lərindən istifadə edir."
        }
        "References credential-dumping techniques (LSASS / Mimikatz)." => {
            "Giriş məlumatlarını çıxarma üsullarına (LSASS / Mimikatz) istinad edir."
        }
        "Contains ransom-note or crypto-payment language." => {
            "Fidye qeydi və ya kripto ödəniş dili ehtiva edir."
        }
        "Uses Windows Script Host automation to launch other programs." => {
            "Digər proqramları işə salmaq üçün Windows Script Host avtomatlaşdırmasından istifadə edir."
        }
        "Contains a remote URL that may download additional content." => {
            "Əlavə məzmun endirə bilən uzaq URL ehtiva edir."
        }
        "Contains a large base64-looking blob that may hide code or data." => {
            "Kod və ya məlumat gizlədə bilən böyük base64-ə bənzər blok ehtiva edir."
        }
        "Uses a double extension to disguise an executable." => {
            "İcra faylını gizlətmək üçün ikiqat uzantıdan istifadə edir."
        }
        "Contains a writable and executable section, a common sign of self-modifying/packed code." => {
            "Yazıla və icra oluna bilən bölmə ehtiva edir; bu, özünü dəyişdirən və ya paketlənmiş kodun adi əlamətidir."
        }
        "The entry point is in the last section, a layout used by packers and crypters." => {
            "Giriş nöqtəsi son bölmədədir; bu düzülüş paketləyicilər və şifrələyicilər tərəfindən istifadə olunur."
        }
        "The import table is empty or unreadable; packed malware often resolves APIs at runtime." => {
            "İdxal cədvəli boşdur və ya oxunmur; paketlənmiş zərərli proqramlar API-ləri çox vaxt işləmə vaxtı tapır."
        }
        "Uses Windows network APIs to contact remote servers." => {
            "Uzaq serverlərlə əlaqə saxlamaq üçün Windows şəbəkə API-lərindən istifadə edir."
        }
        "Contains credential-dumping strings (Mimikatz / Sekurlsa)." => {
            "Giriş məlumatlarını çıxaran sətirlər ehtiva edir (Mimikatz / Sekurlsa)."
        }
        "Contains commands that delete shadow copies or recovery data." => {
            "Kölgə nüsxələrini və ya bərpa məlumatlarını silən əmrlər ehtiva edir."
        }
        "Contains encoded PowerShell command text." => {
            "Kodlanmış PowerShell əmr mətni ehtiva edir."
        }
        "References autostart (Run key / scheduled task) persistence." => {
            "Avtostart (Run açarı / planlaşdırılmış tapşırıq) qalıcılığına istinad edir."
        }
        "Contains commands that disable Defender or the firewall." => {
            "Defender-i və ya firewall-u söndürən əmrlər ehtiva edir."
        }
        "Contains ransom-note text." => "Fidye qeydi mətni ehtiva edir.",
        "Contains process-injection API names in its data although they are not in the import table." => {
            "Məlumatlarında idxal cədvəlində olmasa da proses inyeksiyası API adları var."
        }
        "The executable is a Windows system program, but the startup command itself uses clearly hostile behaviour. PUSA only removes the startup entry and never modifies the Windows file." => {
            "İcra faylı Windows sistem proqramıdır, lakin avtostart əmrinin özü açıq şəkildə düşmən davranış göstərir. PUSA yalnız avtostart qeydini silir və Windows faylını heç vaxt dəyişdirmir."
        }
        "The startup target is inside a Windows-owned folder or is a signed Windows component." => {
            "Avtostart hədəfi Windows-a aid qovluqdadır və ya imzalı Windows komponentidir."
        }
        "A new startup entry appeared while PUSA was monitoring; no known malicious pattern matched, but review it if you did not install anything." => {
            "PUSA monitorinq apararkən yeni avtostart qeydi yarandı; tanınan zərərli nümunə tapılmadı, lakin heç nə quraşdırmamısınızsa, onu yoxlayın."
        }
        "Manually selected for quarantine by the user." => {
            "İstifadəçi tərəfindən əl ilə karantin üçün seçilib."
        }
        "No correlated malware indicators matched the offline rules for this file type." => {
            "Bu fayl növü üçün oflayn qaydalara uyğun əlaqəli zərərli proqram göstəricisi tapılmadı."
        }
        "deleted" => "silindi",
        "was in use and has been scheduled for deletion at the next restart" => {
            "istifadə olunurdu və növbəti yenidən başlatmada silinmək üçün planlaşdırıldı"
        }
        // Protection: inspection report values.
        "High risk: several serious local indicators agree. This is a heuristic warning, not a confirmed malware identification; review the details before deleting anything." => {
            "Yüksək risk: bir neçə ciddi yerli göstərici bir-birini təsdiqləyir. Bu, evristik xəbərdarlıqdır, təsdiqlənmiş zərərli proqram təyini deyil; hər nəyi silməzdən əvvəl təfərrüatlara baxın."
        }
        "Suspicious: at least one serious local indicator was found. Review the indicators and details below before choosing an action." => {
            "Şübhəli: ən azı bir ciddi yerli göstərici tapıldı. Fəaliyyət seçməzdən əvvəl aşağıdakı göstəriciləri və təfərrüatları nəzərdən keçirin."
        }
        "Low risk: only weak indicators were found on this review." => {
            "Aşağı risk: bu yoxlamada yalnız zəif göstəricilər tapıldı."
        }
        "No serious indicators were found. The file is inside a Windows-owned folder, so it is treated as a system component." => {
            "Ciddi göstərici tapılmadı. Fayl Windows-a aid qovluqdadır, ona görə sistem komponenti kimi qiymətləndirilir."
        }
        "No serious indicators were found. The file carries a valid Authenticode signature." => {
            "Ciddi göstərici tapılmadı. Faylda etibarlı Authenticode imzası var."
        }
        "No serious indicators were found by the local heuristics on this review. Heuristics cannot prove that a file is safe." => {
            "Bu yoxlamada yerli evristika ciddi göstərici tapmadı. Evristika faylın təhlükəsiz olduğunu sübut edə bilməz."
        }
        "Valid Authenticode signature (verified locally)" => {
            "Etibarlı Authenticode imzası (yerli yoxlanılıb)"
        }
        "No valid Authenticode signature (unsigned, self-signed or untrusted)" => {
            "Etibarlı Authenticode imzası yoxdur (imzasız, özü-imzalı və ya etibarsız)"
        }
        "Executable" => "İcra faylı",
        "Script" => "Skript",
        "Packed executable" => "Paketlənmiş icra faylı",
        "Windows executable" => "Windows icra faylı",
        "Windows executable (.NET assembly)" => "Windows icra faylı (.NET assembly)",
        "Windows executable (PE)" => "Windows icra faylı (PE)",
        "PE32/.NET managed assembly" => "PE32/.NET idarə olunan assembly",
        "Native PE image" => "Yerli PE obrazı",
        "Overlay: none" => "Əlavə qat: yoxdur",
        "The MZ/PE header is malformed or truncated." => {
            "MZ/PE başlığı pozulub və ya kəsilib."
        }
        "The file has an executable extension but no valid Windows executable header." => {
            "Faylın icra olunan uzantısı var, lakin düzgün Windows icra başlığı yoxdur."
        }
        "Read-only" => "Yalnız oxunur",
        "Hidden" => "Gizli",
        "System" => "Sistem",
        "Archive" => "Arxiv",
        "Reparse point" => "Yenidən təhlil nöqtəsi",
        "Unknown" => "Naməlum",
        "x86 (32-bit)" => "x86 (32-bit)",
        "x64" => "x64",
        "ARM (32-bit)" => "ARM (32-bit)",
        "ARM64" => "ARM64",
        // Backup and restore outcomes.
        "No applications selected for backup." => "Ehtiyat nüsxəsi üçün tətbiq seçilməyib.",
        "No applications could be backed up." => "Heç bir tətbiqin ehtiyat nüsxəsi yaradıla bilmədi.",
        "No applications selected for restore." => "Bərpa üçün tətbiq seçilməyib.",
        // Log lines.
        "Protection: real-time behavioural monitor started." => {
            "Təhlükəsizlik: real vaxt davranış monitoru işə başladı."
        }
        "Protection: real-time behavioural monitor stopped." => {
            "Təhlükəsizlik: real vaxt davranış monitoru dayandı."
        }
        "Checking that the cached MSI is self-contained (this takes a moment)..." => {
            "Keşlənmiş MSI-ın özünü təmin etdiyi yoxlanılır (bir az çəkir)..."
        }
        "Building an exact installer from the original MSI." => {
            "Orijinal MSI-dan dəqiq quraşdırıcı qurulur."
        }
        "No cached MSI found - using file capture." => {
            "Keşlənmiş MSI tapılmadı - fayl çəkməsindən istifadə olunur."
        }
        "No matching AppData folder was found for this application." => {
            "Bu tətbiq üçün uyğun AppData qovluğu tapılmadı."
        }
        "Service apps need administrator rights - installer will ask for them." => {
            "Xidmət tətbiqləri administrator hüquqları tələb edir - quraşdırıcı onları soruşacaq."
        }
        "Shortcuts requested but no main executable was detected - skipped." => {
            "Qısayollar istənildi, lakin əsas icra faylı aşkarlanmadı - ötürüldü."
        }
        "WARNING: captured MSI transform is missing, installing without it." => {
            "XƏBƏRDARLIQ: çəkilmiş MSI transformasiyası yoxdur, o olmadan quraşdırılır."
        }
        "Store package files are installed from Microsoft Store; only user data and registry are captured." => {
            "Microsoft Store paket faylları Microsoft Store-dan quraşdırılır; yalnız istifadəçi məlumatları və registry çəkilir."
        }
        "Microsoft Store apps keep their own Start Menu entry - no shortcut needed." => {
            "Microsoft Store tətbiqləri öz Başlat menyusu qeydini saxlayır - qısayol lazım deyil."
        }
        "Microsoft Store product id could not be resolved now; the setup will try again or open the Store page by package family name." => {
            "Microsoft Store məhsul ID-si indi müəyyən edilə bilmədi; quraşdırıcı yenidən cəhd edəcək və ya paket ailəsi adı ilə Store səhifəsini açacaq."
        }
        _ => return None,
    })
}

fn generated_pattern(en: &str) -> Option<String> {
    // Protection: formatted heuristic reasons.
    if let Some(inner) = en
        .strip_prefix("Stored in a folder malware commonly uses (")
        .and_then(|s| s.strip_suffix(")."))
    {
        return Some(format!(
            "Zərərli proqramların tez-tez istifadə etdiyi qovluqda saxlanılır ({}).",
            inner
        ));
    }
    if let Some(inner) = en
        .strip_prefix("The target is stored in the ")
        .and_then(|s| s.strip_suffix(" folder."))
    {
        return Some(format!("Hədəf {} qovluğunda saxlanılır.", inner));
    }
    if let Some(rest) = en.strip_prefix("High file entropy (") {
        if let Some((value, tail)) = rest.split_once(" bits/byte): ") {
            if tail
                == "the executable is packed, encrypted or compressed, which hides its real code."
            {
                return Some(format!(
                    "Yüksək fayl entropiyası ({} bit/bayt): icra faylı paketlənib, şifrələnib və ya sıxılıb ki, bu da əsl kodunu gizlədir.",
                    value
                ));
            }
        }
    }
    if let Some(inner) = en
        .strip_prefix("A section is named '")
        .and_then(|s| s.strip_suffix("', which is typical of a known executable packer/protector."))
    {
        return Some(format!(
            "Bölmənin adı '{}'-dir; bu, məlum icra faylı paketləyicisi və ya qoruyucusu üçün tipikdir.",
            inner
        ));
    }
    if let Some(inner) = en.strip_suffix(
        " section(s) have very high entropy (> 7.4), indicating encrypted or compressed payloads.",
    ) {
        return Some(format!(
            "{} bölmədə çox yüksək entropiya (> 7.4) var; bu, şifrələnmiş və ya sıxılmış yüklərə işarə edir.",
            inner
        ));
    }
    if let Some(rest) = en.strip_prefix("Very small import table (") {
        if let Some((count, tail)) = rest.split_once(" function(s)): ") {
            if tail == "the program may resolve most APIs dynamically to hide its behaviour." {
                return Some(format!(
                    "Çox kiçik idxal cədvəli ({} funksiya): proqram davranışını gizlətmək üçün API-lərin çoxunu dinamik tapır.",
                    count
                ));
            }
        }
    }
    if let Some(inner) = en
        .strip_prefix("Imports process-injection APIs (")
        .and_then(|s| s.strip_suffix("): code can be written into and run inside another program."))
    {
        return Some(format!(
            "Proses inyeksiyası API-lərini idxal edir ({}): kod başqa proqramın içinə yazıla və orada icra oluna bilər.",
            inner
        ));
    }
    if let Some(inner) = en
        .strip_prefix("Imports keyboard-hook APIs (")
        .and_then(|s| s.strip_suffix("), which keyloggers use to record keystrokes."))
    {
        return Some(format!(
            "Klaviatura qarmağı API-lərini idxal edir ({}); keylogger-lər onlardan düymə vuruşlarını yazmaq üçün istifadə edir.",
            inner
        ));
    }
    if let Some(inner) = en.strip_suffix(
        " bytes of high-entropy data are appended after the last section, a common place to hide a second-stage payload.",
    ) {
        return Some(format!(
            "Son bölmədən sonra {} bayt yüksək entropiyalı məlumat əlavə olunub; bu, ikinci mərhələ yükünü gizlətməyin adi yeridir.",
            inner
        ));
    }
    // Alert reasons, titles and details.
    if let Some(rest) = en.strip_prefix("The module '") {
        const TAIL: &str = "). Modules loaded from Temp/Downloads/Public or with keylogger-style names inside core Windows processes are a strong indicator of code injection or keystroke capture.";
        if rest.ends_with(TAIL) {
            let body = &rest[..rest.len() - TAIL.len()];
            if let Some((module, rest)) = body.split_once(" (") {
                if let Some((path, rest)) = rest.split_once(") is loaded by core process ") {
                    if let Some((proc_name, pid)) = rest.split_once(" (PID ") {
                        return Some(format!(
                            "'{}' modulu ({}) əsas proses {} (PID {}) tərəfindən yüklənib. Temp/Downloads/Public-dən yüklənən modullar və ya əsas Windows proseslərinin içində keylogger adlı modullar kod inyeksiyası və ya düymə vuruşlarının ələ keçirilməsinin güclü göstəricisidir.",
                            module.trim_end_matches('\''),
                            path,
                            proc_name,
                            pid
                        ));
                    }
                }
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Possible keylogger module '") {
        if let Some((module, proc_name)) = rest.split_once("' loaded in ") {
            return Some(format!(
                "Mümkün keylogger modulu '{}' {} prosesində yüklənib",
                module, proc_name
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Suspicious module '") {
        if let Some((module, proc_name)) = rest.split_once("' loaded into ") {
            return Some(format!(
                "Şübhəli modul '{}' {} prosesinə yüklənib",
                module, proc_name
            ));
        }
    }
    if let Some(name) = en.strip_prefix("New startup entry added: ") {
        return Some(format!("Yeni avtostart qeydi əlavə edildi: {}", name));
    }
    if let Some(rest) = en.strip_prefix("PID ") {
        if let Some((pid, rest)) = rest.split_once(" (") {
            if let Some((proc_name, rest)) = rest.split_once(") has parent PID ") {
                if let Some((parent_pid, rest)) = rest.split_once(" (") {
                    if let Some((parent_name, rest)) = rest.split_once(") and was launched by a core Windows process. System processes normally never start command or script hosts; this is a common sign that a program is running code through another process. Location: ") {
                        return Some(format!(
                            "PID {} ({}) valideyn PID {} ({}) ilə işə salınıb və əsas Windows prosesi tərəfindən başladılıb. Sistem prosesləri normalda əmr və ya skript hostlarını heç vaxt başlatmır; bu, proqramın başqa proses vasitəsilə kod işlətdiyinin adi əlamətidir. Yer: {}",
                            pid, proc_name, parent_pid, parent_name, rest
                        ));
                    }
                }
            }
        }
    }
    if let Some((proc, parent)) = en.split_once(" was started by ") {
        if !proc.contains(" (PID ") {
            return Some(format!("{} {} tərəfindən başladıldı", proc, parent));
        }
    }
    if let Some((name, rest)) = en.split_once(" (PID ") {
        if let Some((pid, rest)) = rest.split_once(") was started by system process ") {
            if let Some(parent) = rest.strip_suffix('.') {
                if !name.contains(" was started by ") {
                    return Some(format!(
                        "{} (PID {}) sistem prosesi {} tərəfindən başladıldı.",
                        name, pid, parent
                    ));
                }
            }
        }
    }
    // Protection: quarantine / removal errors.
    for (suffix, az_suffix) in [
        (" is not a regular file.", " adi fayl deyil."),
        (" is not a file.", " fayl deyil."),
    ] {
        if let Some(path) = en.strip_suffix(suffix) {
            return Some(format!("{}{}", path, az_suffix));
        }
    }
    if let Some(path) = en.strip_suffix(" is inside Windows or Program Files and is protected from automatic quarantine. Scan it with Microsoft Defender; if it is confirmed malicious, remove it manually from an elevated prompt.") {
        return Some(format!(
            "{} Windows və ya Program Files daxilindədir və avtomatik karantindən qorunur. Onu Microsoft Defender ilə skan edin; zərərli olduğu təsdiqlənsə, administrator əmri sətrindən əl ilə silin.",
            path
        ));
    }
    if let Some(rest) = en.strip_prefix("Cannot create the quarantine folder ") {
        if let Some((path, e)) = rest.split_once(": ") {
            return Some(format!("Karantin qovluğu {} yaradıla bilmədi: {}", path, e));
        }
    }
    if let Some(rest) = en.strip_prefix("Cannot quarantine ") {
        if let Some((path, rest)) = rest.split_once(": ") {
            if let Some(e) = rest.strip_suffix(
                ". Close the program that is using the file (or restart Windows) and try again.",
            ) {
                return Some(format!(
                    "{} karantinə alına bilmədi: {}. Faylı istifadə edən proqramı bağlayın (və ya Windows-u yenidən başladın) və təkrar cəhd edin.",
                    path, e
                ));
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Cannot write quarantine metadata ") {
        if let Some((path, e)) = rest.split_once(": ") {
            return Some(format!(
                "Karantin metadatası {} yazıla bilmədi: {}",
                path, e
            ));
        }
    }
    if let Some(path) = en
        .strip_prefix("The quarantined copy ")
        .and_then(|s| s.strip_suffix(" no longer exists."))
    {
        return Some(format!("Karantin nüsxəsi {} artıq mövcud deyil.", path));
    }
    if let Some(path) =
        en.strip_suffix(" already exists. Move or rename it before restoring this file.")
    {
        return Some(format!(
            "{} artıq mövcuddur. Bu faylı bərpa etməzdən əvvəl onu köçürün və ya adını dəyişin.",
            path
        ));
    }
    if let Some(path) =
        en.strip_suffix(" is inside Windows or Program Files; PUSA will not restore files there.")
    {
        return Some(format!(
            "{} Windows və ya Program Files daxilindədir; PUSA oraya fayl bərpa etmir.",
            path
        ));
    }
    if let Some(path) = en.strip_suffix(
        " is inside Windows or Program Files and is protected from automatic deletion.",
    ) {
        return Some(format!(
            "{} Windows və ya Program Files daxilindədir və avtomatik silmədən qorunur.",
            path
        ));
    }
    if let Some(rest) = en.strip_prefix("Cannot delete ") {
        if let Some((path, _)) = rest.split_once(": the file is in use and could not be scheduled for deletion. Close the program using it, or delete it manually from Safe Mode.") {
            return Some(format!(
                "{} silinə bilmədi: fayl istifadədədir və silinmək üçün planlaşdırıla bilmədi. Onu istifadə edən proqramı bağlayın və ya Safe Mode-da əl ilə silin.",
                path
            ));
        }
    }
    // Generic formatted errors shared by several modules.
    if let Some(inner) = en.strip_prefix("Cannot read backup ") {
        if let Some((path, e)) = inner.split_once(": ") {
            return Some(format!("Ehtiyat nüsxəsi {} oxuna bilmədi: {}", path, e));
        }
    }
    if let Some(inner) = en.strip_prefix("Cannot create backup ") {
        if let Some((path, rest)) = inner.split_once(": ") {
            if rest == "no free file name." {
                return Some(format!(
                    "Ehtiyat nüsxəsi {} yaradıla bilmədi: boş fayl adı yoxdur.",
                    path
                ));
            }
            return Some(format!(
                "Ehtiyat nüsxəsi {} yaradıla bilmədi: {}",
                path, rest
            ));
        }
    }
    for (prefix, az_prefix) in [
        (
            "Cannot serialise backup manifest: ",
            "Ehtiyat nüsxəsinin manifesti yazıla bilmədi: ",
        ),
        (
            "Cannot write backup manifest: ",
            "Ehtiyat nüsxəsinin manifesti yazıla bilmədi: ",
        ),
        (
            "Cannot read backup manifest: ",
            "Ehtiyat nüsxəsinin manifesti oxuna bilmədi: ",
        ),
        (
            "Invalid backup manifest: ",
            "Ehtiyat nüsxəsinin manifesti etibarsızdır: ",
        ),
        (
            "Cannot finish backup: ",
            "Ehtiyat nüsxəsi tamamlana bilmədi: ",
        ),
        (
            "Cannot add folder to payload: ",
            "Qovluq yükə əlavə oluna bilmədi: ",
        ),
        (
            "Cannot finish payload archive: ",
            "Yük arxivi tamamlana bilmədi: ",
        ),
        (
            "Cannot flush payload archive: ",
            "Yük arxivi yazıla bilmədi: ",
        ),
        (
            "Cannot serialise setup manifest: ",
            "Quraşdırıcı manifesti yazıla bilmədi: ",
        ),
        ("Cannot write installer: ", "Quraşdırıcı yazıla bilmədi: "),
        (
            "Cannot reopen staged payload: ",
            "Hazırlanmış yük yenidən açıla bilmədi: ",
        ),
        (
            "Cannot read staged payload: ",
            "Hazırlanmış yük oxuna bilmədi: ",
        ),
        (
            "Cannot append payload to installer: ",
            "Yük quraşdırıcıya əlavə oluna bilmədi: ",
        ),
        (
            "Cannot write installer trailer: ",
            "Quraşdırıcının sonluğu yazıla bilmədi: ",
        ),
        (
            "Cannot finish installer: ",
            "Quraşdırıcı tamamlana bilmədi: ",
        ),
        (
            "WARNING: the grayscale PUSA icon could not be embedded: ",
            "XƏBƏRDARLIQ: boz PUSA ikonu yerləşdirilə bilmədi: ",
        ),
    ] {
        if let Some(rest) = en.strip_prefix(prefix) {
            return Some(format!("{}{}", az_prefix, rest));
        }
    }
    for (prefix, az_prefix) in [
        ("Could not read ", "Oxuna bilmədi "),
        ("Cannot create ", "Yaradıla bilmədi "),
        ("Cannot read ", "Oxuna bilmədi "),
        ("Cannot write ", "Yazıla bilmədi "),
        ("Cannot open ", "Açıla bilmədi "),
        ("Cannot restore ", "Bərpa oluna bilmədi "),
        ("Cannot stat ", "Vəziyyəti oxuna bilmədi "),
    ] {
        if let Some(rest) = en.strip_prefix(prefix) {
            if let Some((path, e)) = rest.split_once(": ") {
                return Some(format!("{}{}: {}", az_prefix, path, e));
            }
        }
    }
    if let Some((name, rest)) = en
        .strip_prefix("WARNING: could not add ")
        .and_then(|s| s.split_once(" to backup: "))
    {
        return Some(format!(
            "XƏBƏRDARLIQ: {} ehtiyat nüsxəsinə əlavə edilə bilmədi: {}",
            name, rest
        ));
    }
    if let Some(rest) = en.strip_prefix("WARNING: could not back up ") {
        if let Some((name, e)) = rest.split_once(": ") {
            return Some(format!(
                "XƏBƏRDARLIQ: {} üçün ehtiyat nüsxəsi yaradıla bilmədi: {}",
                name, e
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("WARNING: cannot update the embedded setup for ") {
        if let Some((name, e)) = rest.split_once(": ") {
            return Some(format!(
                "XƏBƏRDARLIQ: {} üçün daxil edilmiş quraşdırıcı yenilənə bilmədi: {}",
                name, e
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("WARNING: could not remove ") {
        return Some(format!("XƏBƏRDARLIQ: silinə bilmədi {}", rest));
    }
    if let Some(rest) = en.strip_prefix("WARNING: could not copy scheduled task ") {
        if let Some((task, e)) = rest.split_once(": ") {
            return Some(format!(
                "XƏBƏRDARLIQ: planlaşdırılmış tapşırıq köçürülə bilmədi {}: {}",
                task, e
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("WARNING: could not copy ") {
        return Some(format!("XƏBƏRDARLIQ: köçürülə bilmədi {}", rest));
    }
    if let Some(rest) = en.strip_prefix("WARNING: some files could not be copied from ") {
        return Some(format!(
            "XƏBƏRDARLIQ: bəzi fayllar buradan köçürülə bilmədi: {}",
            rest
        ));
    }
    if let Some(count) = en
        .strip_prefix("WARNING: ")
        .and_then(|s| s.strip_suffix(" more item(s) could not be removed."))
    {
        if count.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!(
                "XƏBƏRDARLIQ: daha {} element silinə bilmədi.",
                count
            ));
        }
    }
    if let Some(count) = en
        .strip_prefix("WARNING: ")
        .and_then(|s| s.strip_suffix(" more file(s) could not be copied."))
    {
        if count.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!(
                "XƏBƏRDARLIQ: daha {} fayl köçürülə bilmədi.",
                count
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Removed registry key: ") {
        return Some(format!("Registry açarı silindi: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Removed AppData folder: ") {
        return Some(format!("AppData qovluğu silindi: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Removed service: ") {
        return Some(format!("Xidmət silindi: {}", rest));
    }
    if let Some(name) = en.strip_prefix("Updated the embedded setup for ") {
        if let Some(name) = name.strip_suffix('.') {
            return Some(format!(
                "{} üçün daxil edilmiş quraşdırıcı yeniləndi.",
                name
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Installed ") {
        if let Some(count) = rest.strip_suffix(" application(s).") {
            if count.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("{} tətbiq quraşdırıldı.", count));
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Backup created: ") {
        // Format: "<path> (<count> application(s), <size>)"
        if let Some(open) = rest.rfind(" (") {
            let path = &rest[..open];
            let tail = &rest[open + 2..];
            if let Some(tail) = tail.strip_suffix(')') {
                if let Some((count, rest)) = tail.split_once(" application(s), ") {
                    if count.chars().all(|c| c.is_ascii_digit()) {
                        return Some(format!(
                            "Ehtiyat nüsxəsi yaradıldı: {} ({} tətbiq, {})",
                            path, count, rest
                        ));
                    }
                }
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Installing ") {
        if let Some(name) = rest.strip_suffix("...") {
            return Some(format!("{} quraşdırılır...", name));
        }
    }
    if let Some(rest) = en.strip_prefix("Backing up ") {
        if let Some(name) = rest.strip_suffix("...") {
            return Some(format!("{} ehtiyat nüsxəsi yaradılır...", name));
        }
    }
    if let Some(rest) = en.strip_prefix("Script (.") {
        if let Some(ext) = rest.strip_suffix(')') {
            return Some(format!("Skript (.{})", ext));
        }
    }
    // Protection: inspection structure lines and log lines.
    if let Some(rest) = en.strip_prefix("Architecture: ") {
        return Some(format!("Arxitektura: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Format: ") {
        return Some(format!("Format: {}", generated_exact(rest).unwrap_or(rest)));
    }
    if let Some(rest) = en.strip_prefix("Sections: ") {
        return Some(format!("Bölmələr: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Entry point: ") {
        return Some(format!("Giriş nöqtəsi: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Overlay: ") {
        if let Some((size, rest)) = rest.split_once(" byte(s) after the last section (entropy ") {
            if let Some(entropy) = rest.strip_suffix(" bits/byte)") {
                return Some(format!(
                    "Əlavə qat: son bölmədən sonra {} bayt (entropiya {} bit/bayt)",
                    size, entropy
                ));
            }
        }
        if let Some(size) = rest.strip_suffix(" byte(s) after the last section") {
            return Some(format!("Əlavə qat: son bölmədən sonra {} bayt", size));
        }
    }
    if let Some(rest) = en.strip_prefix("Imports: ") {
        if let Some((left, dlls)) = rest.split_once(" function(s) from ") {
            if let Some(dlls) = dlls.strip_suffix(" DLL(s)") {
                return Some(format!("İdxal: {} DLL-dən {} funksiya", dlls, left));
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Readable text script: ") {
        if let Some(bytes) = rest.strip_suffix(" byte(s) sampled.") {
            return Some(format!(
                "Oxuna bilən mətn skripti: {} bayt nümunə götürüldü.",
                bytes
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Protection: startup baseline recorded (") {
        if let Some(count) = rest.strip_suffix(" entries).") {
            return Some(format!(
                "Təhlükəsizlik: başlanğıc vəziyyəti qeydə alındı ({} qeyd).",
                count
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Protection: scanned ") {
        if let Some(count) = rest.strip_suffix(" files...") {
            return Some(format!("Təhlükəsizlik: {} fayl skan edildi...", count));
        }
    }
    if let Some(rest) = en.strip_prefix("Protection: scan limit of ") {
        if let Some(count) = rest.split_once(" files reached;").map(|(c, _)| c) {
            return Some(format!(
                "Təhlükəsizlik: {} fayl həddinə çatıldı; tam əhatə üçün skanı kiçik qovluğa yönəldin.",
                count
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Captured ") {
        if let Some((count, services)) = rest.split_once(" Windows service(s): ") {
            return Some(format!("{} Windows xidməti çəkildi: {}", count, services));
        }
    }
    if let Some(rest) = en.strip_prefix("Packing payload (") {
        if let Some(count) = rest.strip_suffix(" files)...") {
            return Some(format!("Yük yığılır ({} fayl)...", count));
        }
    }
    if let Some(rest) = en.strip_prefix("Scheduled task matched the install folder: ") {
        return Some(format!(
            "Planlaşdırılmış tapşırıq quraşdırma qovluğu ilə uyğunlaşdı: {}",
            rest
        ));
    }
    if let Some(rest) = en.strip_prefix("Including scheduled task: ") {
        return Some(format!("Planlaşdırılmış tapşırıq daxil edilir: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Skipped uncertain scheduled task: ") {
        return Some(format!(
            "Qeyri-müəyyən planlaşdırılmış tapşırıq atlandı: {}",
            rest
        ));
    }
    if let Some(rest) = en.strip_prefix("Scheduled tasks: ") {
        return Some(format!("Planlaşdırılmış tapşırıqlar: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Task Scheduler unavailable: ") {
        return Some(format!("Task Scheduler əlçatan deyil: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Task Scheduler connect failed: ") {
        return Some(format!("Task Scheduler ilə bağlantı alınmadı: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Cannot open the task folder: ") {
        return Some(format!("Tapşırıq qovluğu açıla bilmədi: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Windows Firewall unavailable: ") {
        return Some(format!("Windows Firewall əlçatan deyil: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Windows Firewall rules unavailable: ") {
        return Some(format!(
            "Windows Firewall qaydaları əlçatan deyil: {}",
            rest
        ));
    }
    if let Some(rest) = en.strip_prefix("Copying ") {
        if let Some((src, dst)) = rest.split_once(" -> ") {
            return Some(format!("Köçürülür {} -> {}", src, dst));
        }
    }
    if let Some(rest) = en.strip_prefix("Copying AppData ") {
        if let Some((src, dst)) = rest.split_once(" -> ") {
            return Some(format!("AppData köçürülür {} -> {}", src, dst));
        }
    }
    if let Some(rest) = en.strip_prefix("Registry, AppData & services scan: ") {
        if let Some(counts) = rest.strip_suffix(" protected.") {
            if let Some((before, protected)) = counts.rsplit_once(", ") {
                if let Some((installed, leftovers)) = before.split_once(" installed item(s), ") {
                    if let Some((leftover_count, details)) = leftovers.split_once(" leftover(s) (")
                    {
                        if let Some(details) = details.strip_suffix(')') {
                            if let Some((registry, tail)) = details.split_once(" registry, ") {
                                if let Some((appdata, services)) = tail.split_once(" AppData, ") {
                                    if let Some(services) = services.strip_suffix(" service(s)") {
                                        return Some(format!(
                                            "Registry, AppData və xidmətlər skanı: {} quraşdırılmış element, {} qalıq ({} registry, {} AppData, {} xidmət), {} qorunur.",
                                            installed, leftover_count, registry, appdata, services, protected
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Cleanup finished: ") {
        if let Some((summary, failed)) = rest.rsplit_once(", ") {
            if let Some(failed) = failed.strip_suffix(" failed.") {
                if let Some((removed_count, details)) = summary.split_once(" removed (") {
                    if let Some(details) = details.strip_suffix(')') {
                        if let Some((registry, tail)) = details.split_once(" registry, ") {
                            if let Some((appdata, services)) = tail.split_once(" AppData, ") {
                                if let Some(services) = services.strip_suffix(" service(s)") {
                                    return Some(format!(
                                        "Təmizlik tamamlandı: {} silindi ({} registry, {} AppData, {} xidmət), {} alınmadı.",
                                        removed_count, registry, appdata, services, failed
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(count) = en
        .strip_prefix("Skipped ")
        .and_then(|s| s.strip_suffix(" application(s) that could not be captured."))
    {
        if count.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("Çəkilə bilməyən {} tətbiq ötürüldü.", count));
        }
    }
    if let Some(rest) = en.strip_prefix(' ') {
        if let Some(count) = rest.strip_suffix(" failed - see the log for details.") {
            if count.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!(
                    " {} uğursuz oldu - təfərrüatlar üçün hesabata baxın.",
                    count
                ));
            }
        }
    }
    if let Some(rest) = en.strip_prefix("Microsoft Store package: ") {
        return Some(format!("Microsoft Store paketi: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("Looking up the Microsoft Store product id for ") {
        if let Some(name) = rest.strip_suffix("...") {
            return Some(format!(
                "{} üçün Microsoft Store məhsul ID-si axtarılır...",
                name
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Microsoft Store product id: ") {
        return Some(format!("Microsoft Store məhsul ID: {}", rest));
    }
    if let Some(rest) = en.strip_prefix("No per-user package data folder was found for ") {
        if let Some(name) = rest.strip_suffix('.') {
            return Some(format!(
                "{} üçün istifadəçiyə aid paket məlumat qovluğu tapılmadı.",
                name
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Microsoft Store package data captured: ") {
        return Some(format!(
            "Microsoft Store paket məlumatları çəkildi: {}",
            rest
        ));
    }
    if let Some(rest) = en.strip_prefix("Copying Microsoft Store package data ") {
        if let Some((src, dst)) = rest.split_once(" -> ") {
            return Some(format!(
                "Microsoft Store paket məlumatları köçürülür {} -> {}",
                src, dst
            ));
        }
    }
    if let Some(count) = en
        .strip_prefix("WARNING: ")
        .and_then(|s| s.strip_suffix(" more package file(s) could not be copied."))
    {
        if count.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!(
                "XƏBƏRDARLIQ: daha {} paket faylı köçürülə bilmədi.",
                count
            ));
        }
    }
    if let Some(rest) = en.strip_prefix("Unable to install ") {
        return Some(format!("Quraşdırıla bilmədi: {}", rest));
    }
    None
}

/// Split `text` around a list of separators in order.
#[allow(dead_code)]
fn split_segments<'a>(mut text: &'a str, seps: &[&str]) -> Option<Vec<&'a str>> {
    let mut out = Vec::with_capacity(seps.len() + 1);
    for sep in seps {
        let (head, tail) = text.split_once(sep)?;
        out.push(head);
        text = tail;
    }
    out.push(text);
    Some(out)
}

/// Replace `{}` placeholders in a translated template in order. Templates
/// come from `tr_template`, so longer hints/status messages can be localised
/// with the same helper as fixed labels.
pub fn trf(en: &'static str, args: &[&str]) -> String {
    let mut out = tr_template(en).to_string();
    for arg in args {
        if let Some(pos) = out.find("{}") {
            out.replace_range(pos..pos + 2, arg);
        }
    }
    out
}

/// Translate a progress bar caption produced by the worker modules. The
/// workers themselves stay language-neutral; the display layer localises the
/// caption just before it is painted.
pub fn progress_label(label: &str) -> String {
    if active() == Lang::English {
        return label.to_string();
    }
    const STATIC: &[(&str, &str)] = &[
        (
            "Unpacking the PickMeApp setup",
            "PickMeApp quraşdırıcısı açılır",
        ),
        (
            "Creating the backup file",
            "Ehtiyat nüsxəsi faylı yaradılır",
        ),
        ("Restoring applications", "Tətbiqlər bərpa olunur"),
        (
            "Preparing the backup file",
            "Ehtiyat nüsxəsi faylı hazırlanır",
        ),
        (
            "Writing the backup manifest",
            "Ehtiyat nüsxəsinin manifesti yazılır",
        ),
        (
            "Extracting the embedded setup",
            "Daxil edilmiş quraşdırıcı açılır",
        ),
        ("Cleaning up", "Təmizlənir"),
        ("Copying application files", "Tətbiq faylları köçürülür"),
        (
            "Checking the installed application",
            "Quraşdırılmış tətbiq yoxlanılır",
        ),
        (
            "Building an installer from the MSI",
            "MSI-dən quraşdırıcı qurulur",
        ),
        ("Finishing the installer", "Quraşdırıcı tamamlanır"),
        ("Collecting application files", "Tətbiq faylları toplanır"),
        ("Collecting AppData", "AppData toplanır"),
        (
            "Copying Microsoft Store package data",
            "Microsoft Store paket məlumatları köçürülür",
        ),
        ("Removing unreadable files", "Oxunmayan fayllar çıxarılır"),
        (
            "Capturing registry settings",
            "Registry parametrləri çəkilir",
        ),
        (
            "Detecting executable and OS integration",
            "İcra faylı və OS inteqrasiyası aşkarlanır",
        ),
        ("Preparing the installer", "Quraşdırıcı hazırlanır"),
        (
            "Packing files into the setup",
            "Fayllar quraşdırıcıya yığılır",
        ),
        ("Finishing the setup", "Quraşdırıcı tamamlanır"),
        ("Packing files", "Fayllar yığılır"),
        (
            "Extracting the PickMeApp container",
            "PickMeApp konteyneri açılır",
        ),
        ("Decoding the .tap payload", ".tap yükü deşifrə olunur"),
        ("Staging payload files", "Yük faylları hazırlanır"),
        ("Packing the new setup", "Yeni quraşdırıcı yığılır"),
    ];
    for (en, az) in STATIC {
        if label == *en {
            return (*az).to_string();
        }
    }
    const PREFIXES: &[(&str, &str)] = &[
        ("Capturing ", "{} çəkilir"),
        ("Backing up ", "{} ehtiyat nüsxəsi yaradılır"),
        ("Restoring ", "{} bərpa olunur"),
        ("Installing ", "{} quraşdırılır"),
        ("Adding ", "{} ehtiyat nüsxəsi faylına əlavə olunur"),
    ];
    for (prefix, az_pattern) in PREFIXES {
        if let Some(rest) = label.strip_prefix(prefix) {
            if prefix == &"Adding " {
                if let Some(name) = rest.strip_suffix(" to the backup file") {
                    return trf("Adding {} to the backup file", &[name]);
                }
            }
            return az_pattern.replace("{}", rest);
        }
    }
    label.to_string()
}

fn az_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        if minutes > 0 {
            format!("{} saat {} dəq", hours, minutes)
        } else {
            format!("{} saat", hours)
        }
    } else if minutes > 0 {
        if seconds > 0 {
            format!("{} dəq {} san", minutes, seconds)
        } else {
            format!("{} dəq", minutes)
        }
    } else {
        format!("{} san", seconds)
    }
}

/// Progress-bar text with an estimated time remaining.
pub fn progress_text(label: &str, percent: i32, eta_secs: Option<f64>, estimating: bool) -> String {
    match active() {
        Lang::English => match eta_secs {
            Some(secs) => format!(
                "{}  {}%  ·  ~{} left",
                label,
                percent,
                crate::progress::format_duration(secs)
            ),
            None => format!(
                "{}  {}%  ·  {}",
                label,
                percent,
                if estimating {
                    "estimating time..."
                } else {
                    "almost done"
                }
            ),
        },
        Lang::Azerbaijani => match eta_secs {
            Some(secs) => format!(
                "{}  {}%  ·  təxminən {} qaldı",
                label,
                percent,
                az_duration(secs)
            ),
            None => format!(
                "{}  {}%  ·  {}",
                label,
                percent,
                if estimating {
                    "vaxt hesablanır..."
                } else {
                    "az qalıb"
                }
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Tests share the global interface language, so serialise the ones that
    /// switch it instead of letting parallel tests reset each other mid-check.
    static LANGUAGE_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn language_keys_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_key(lang.key()), Some(lang));
        }
        assert_eq!(Lang::from_key("  AZ "), Some(Lang::Azerbaijani));
        assert_eq!(Lang::from_key("unknown"), None);
    }

    #[test]
    fn azerbaijani_translates_tab_labels_and_hints() {
        let _guard = LANGUAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active(Lang::English);
        assert_eq!(tr("Settings"), "Settings");
        set_active(Lang::Azerbaijani);
        assert_eq!(tr("Settings"), "Tənzimləmələr");
        assert_eq!(tr("Capture & Back up"), "Çək və ehtiyat nüsxəsi");
        assert_eq!(tr("Capture & build setup"), "Ehtiyyat nüsxəsini çıxart");
        assert_eq!(tr("Open location"), "Yerini aç");
        assert_eq!(tr("Protection"), "Təhlükəsizlik");
        assert_eq!(tr("Log"), "Hesabat");
        assert_eq!(
            tr("Registry, AppData & services"),
            "Registry, AppData və xidmətlər"
        );
        assert_eq!(tr("MEDIUM"), "Belə də");
        assert_eq!(
            trf(
                "Loaded {} application(s): {} installed, {} system component(s).",
                &["166", "27", "139"]
            ),
            "166 tətbiq yükləndi: 27 quraşdırılmış, 139 sistem komponenti."
        );
        assert!(tr_template(
            "This is the first tab on a fresh install. Pick an installed application and press Capture & build setup to package its files, registry keys and AppData. Switch to Backup to create a .psbu backup of one or more applications."
        )
        .contains("Ehtiyyat nüsxəsini çıxart düyməsinə bas"));
        assert_eq!(tr(this_missing_key()), this_missing_key());
        set_active(Lang::English);
    }

    fn this_missing_key() -> &'static str {
        "PUSA internal test string"
    }

    #[test]
    fn progress_text_includes_eta() {
        let _guard = LANGUAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active(Lang::English);
        let text = progress_text("Backing up Files", 50, Some(65.0), true);
        assert!(text.contains("50%"));
        assert!(text.contains("~1:05 left"));
        set_active(Lang::Azerbaijani);
        let text = progress_text("Backing up Files", 50, Some(65.0), true);
        assert!(text.contains("təxminən 1 dəq 5 san qaldı"));
        set_active(Lang::English);
    }

    #[test]
    fn generated_worker_strings_translate() {
        let _guard = LANGUAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active(Lang::Azerbaijani);
        assert_eq!(
            tr_generated("No applications selected for backup."),
            "Ehtiyat nüsxəsi üçün tətbiq seçilməyib."
        );
        assert_eq!(log_level("XƏTA: problem"), Some(LogLevel::Error));
        assert_eq!(log_level("XƏBƏRDARLIQ: diqqət"), Some(LogLevel::Warning));
        assert_eq!(log_level("ERROR: failed"), Some(LogLevel::Error));
        assert_eq!(log_level("ordinary line"), None);
        assert!(
            tr_generated("setup.exe was started by explorer.exe").contains("tərəfindən başladıldı")
        );
        assert!(
            tr_generated("Registry, AppData & services scan: 2 installed item(s), 1 leftover(s) (0 registry, 0 AppData, 1 service(s)), 3 protected.")
                .contains("2 quraşdırılmış element, 1 qalıq (0 registry, 0 AppData, 1 xidmət), 3 qorunur.")
        );
        assert!(
            tr_generated("Removed service: HKLM\\SYSTEM\\CurrentControlSet\\Services\\OldSvc")
                .contains("Xidmət silindi: HKLM\\SYSTEM\\CurrentControlSet\\Services\\OldSvc")
        );
        assert!(
            tr_generated("Backup created: C:\\b.psbu (2 application(s), 10 KB)")
                .contains("Ehtiyat nüsxəsi yaradıldı: C:\\b.psbu (2 tətbiq, 10 KB)")
        );
        assert!(tr_generated(
            "Imports process-injection APIs (WriteProcessMemory): code can be written into and run inside another program."
        )
        .contains("Proses inyeksiyası"));
        assert!(tr_generated(
            "The module 'evil.dll' (C:\\Temp\\evil.dll) is loaded by core process explorer.exe (PID 42). Modules loaded from Temp/Downloads/Public or with keylogger-style names inside core Windows processes are a strong indicator of code injection or keystroke capture."
        )
        .starts_with("'evil.dll' modulu"));
        // Unknown text passes through untranslated.
        assert_eq!(tr_generated("arbitrary diagnostic"), "arbitrary diagnostic");
        set_active(Lang::English);
        assert_eq!(
            tr_generated("No applications selected for backup."),
            "No applications selected for backup."
        );
    }

    #[test]
    fn formatted_templates_translate_each_placeholder() {
        let _guard = LANGUAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active(Lang::Azerbaijani);
        let text = trf("Stopped process: {} (PID {})", &["setup.exe", "4242"]);
        assert_eq!(text, "Dayandırılan proses: setup.exe (PID 4242)");
        set_active(Lang::English);
        assert_eq!(
            trf("Create backup ({} selected)", &["3"]),
            "Create backup (3 selected)"
        );
    }
}
