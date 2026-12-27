//! Native texts in the languages of the console.
pub struct Text {
    pub open: &'static str,
    pub login: &'static str,
    pub background: &'static str,
    pub channel: &'static str,
    pub channels: [&'static str; 4],
    pub check: &'static str,
    pub quit: &'static str,
    pub up_to_date: &'static str,
    pub confirm_update: &'static str,
    pub update_failed: &'static str,
    pub unpackaged: &'static str,
    pub cannot_save: &'static str,
    pub cannot_run: &'static str,
}

const EN: Text = Text {
    up_to_date: "No newer build is available.",
    confirm_update: "Download, verify and install this update? The gateway will restart.",
    update_failed: "Update failed",
    unpackaged: "Use an installed desktop package for automatic updates.",
    open: "Open gyrcora",
    login: "Start at login",
    background: "Keep running when the window is closed",
    channel: "Update channel",
    channels: ["Release", "Beta", "Dev", "Alpha"],
    check: "Check for updates…",
    quit: "Quit gyrcora",
    cannot_save: "The setting could not be saved",
    cannot_run: "gyrcora cannot run",
};
const RU: Text = Text {
    up_to_date: "Новых версий нет.",
    confirm_update: "Скачать, проверить и установить обновление? Шлюз перезапустится.",
    update_failed: "Ошибка обновления",
    unpackaged: "Для обновления установите приложение из пакета.",
    open: "Открыть gyrcora",
    login: "Запускать при входе в систему",
    background: "Продолжать работу после закрытия окна",
    channel: "Канал обновлений",
    channels: [
        "Стабильный (Release)",
        "Бета (Beta)",
        "Разработка (Dev)",
        "Альфа (Alpha)",
    ],
    check: "Проверить обновления…",
    quit: "Выйти из gyrcora",
    cannot_save: "Не удалось сохранить настройку",
    cannot_run: "Не удалось запустить gyrcora",
};
const ZH_CN: Text = Text {
    up_to_date: "已是最新版本。",
    confirm_update: "下载、验证并安装此更新？网关将重新启动。",
    update_failed: "更新失败",
    unpackaged: "请先安装桌面发行包，才能在应用内升级。",
    open: "打开 gyrcora",
    login: "开机自动启动",
    background: "关闭窗口后继续在后台运行",
    channel: "更新渠道",
    channels: [
        "正式版 (Release)",
        "测试版 (Beta)",
        "开发版 (Dev)",
        "预览版 (Alpha)",
    ],
    check: "检查更新…",
    quit: "退出 gyrcora",
    cannot_save: "无法保存设置",
    cannot_run: "gyrcora 无法运行",
};
const ZH_TW: Text = Text {
    up_to_date: "已是最新版本。",
    confirm_update: "下載、驗證並安裝此更新？閘道將重新啟動。",
    update_failed: "更新失敗",
    unpackaged: "請先安裝桌面發行套件，才能在應用程式內升級。",
    open: "開啟 gyrcora",
    login: "開機時自動啟動",
    background: "關閉視窗後繼續在背景執行",
    channel: "更新通道",
    channels: [
        "正式版 (Release)",
        "測試版 (Beta)",
        "開發版 (Dev)",
        "預覽版 (Alpha)",
    ],
    check: "檢查更新…",
    quit: "結束 gyrcora",
    cannot_save: "無法儲存設定",
    cannot_run: "gyrcora 無法執行",
};

/// The first language of the user that has a translation.
pub fn system() -> &'static Text {
    sys_locale::get_locales()
        .find_map(|locale| translation(&locale))
        .unwrap_or(&EN)
}

fn translation(locale: &str) -> Option<&'static Text> {
    let locale = locale.to_ascii_lowercase();
    let mut tags = locale.split(['-', '_', '.']);
    match tags.next()? {
        "en" => Some(&EN),
        "ru" => Some(&RU),
        // The script comes before the region, as in zh-Hans-HK.
        "zh" => Some(
            match tags.find(|tag| matches!(*tag, "hans" | "hant" | "tw" | "hk" | "mo")) {
                None | Some("hans") => &ZH_CN,
                Some(_) => &ZH_TW,
            },
        ),
        _ => None,
    }
}
