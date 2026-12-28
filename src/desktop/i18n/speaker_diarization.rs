//! Labs › Speaker diarization strings: the Labs card and localized anonymous
//! voice cluster labels (`Speaker 1`, `Speaker 2`, …) in Meeting Detail.
//!
//! Not yet reviewed by native speakers, like their neighbouring tables.

/// Columns: Polish, Chinese (Simplified), Japanese, German, Spanish, Ukrainian.
#[rustfmt::skip]
pub(super) const TRANSLATIONS: &[(&str, [&str; 6])] = &[
    ("Voice recognition", ["Rozpoznawanie głosów", "声纹识别", "声紋認識", "Stimmenerkennung", "Reconocimiento de voces", "Розпізнавання голосів"]),
    ("Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings", ["Rozpoznawaj głosy za pomocą CAM++. Szyfruj i zapisuj lokalnie próbki cech głosu z nowych i wcześniejszych spotkań. Sprawdzaj głosy w Spotkaniach", "使用 CAM++ 识别重复出现的声音。在本地加密保存新旧会议的声纹。在会议中查看声音", "CAM++ で同じ話者の声を認識。過去と今後の会議の声紋を暗号化して端末に保存します。会議で声を確認できます", "Wiederkehrende Stimmen mit CAM++ erkennen. Stimmabdrücke neuer und früherer Meetings lokal verschlüsselt speichern und unter Meetings prüfen", "Reconoce voces recurrentes con CAM++. Guarda huellas de voz cifradas localmente para reuniones nuevas y anteriores. Revísalas en Reuniones", "Розпізнавайте знайомі голоси за допомогою CAM++. Зберігайте зашифровані відбитки голосів з нових і минулих зустрічей локально. Переглядайте голоси в зустрічах"]),
    ("Speaker diarization", ["Rozróżnianie rozmówców", "发言人分离", "話者の識別", "Sprechertrennung", "Separación de interlocutores", "Розрізнення мовців"]),
    ("Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device", ["Rozróżnia zdalnych rozmówców po głosie w transkrypcjach spotkań jako Rozmówca 1, Rozmówca 2 itd., lokalnie na tym urządzeniu", "在本设备上按声音区分会议转写中的远端发言人，标为发言人 1、发言人 2 等", "会議の文字起こしでリモートの話者を声で区別し、このデバイス上で話者 1、話者 2 のように表示します", "Entfernte Sprecher in Meeting-Transkripten auf diesem Gerät anhand ihrer Stimme als Sprecher 1, Sprecher 2 usw. unterscheiden", "Distingue por la voz a los interlocutores remotos en las transcripciones de reuniones como Interlocutor 1, Interlocutor 2, etc., en este dispositivo", "Розрізняє віддалених мовців за голосом у транскриптах зустрічей як Мовець 1, Мовець 2 тощо на цьому пристрої"]),
    ("Speaker {}", ["Rozmówca {}", "发言人 {}", "話者 {}", "Sprecher {}", "Interlocutor {}", "Мовець {}"]),
];

pub(super) const FRENCH: &[(&str, &str)] = &[
    ("Voice recognition", "Reconnaissance des voix"),
    (
        "Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings",
        "Reconnaître les voix récurrentes avec CAM++. Conserver localement les empreintes vocales chiffrées des réunions passées et à venir. Vérifier les voix dans Réunions",
    ),
    ("Speaker diarization", "Séparation des intervenants"),
    (
        "Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device",
        "Distingue par la voix les intervenants distants dans les transcriptions de réunion sous la forme Intervenant 1, Intervenant 2, etc., sur cet appareil",
    ),
    ("Speaker {}", "Intervenant {}"),
];

pub(super) const PORTUGUESE: &[(&str, &str)] = &[
    ("Voice recognition", "Reconhecimento de vozes"),
    (
        "Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings",
        "Reconheça vozes recorrentes com CAM++. Guarde localmente impressões vocais criptografadas de reuniões novas e anteriores. Confira as vozes em Reuniões",
    ),
    ("Speaker diarization", "Separação de quem fala"),
    (
        "Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device",
        "Diferencia pela voz os participantes remotos nas transcrições de reunião como Participante 1, Participante 2 e assim por diante, neste dispositivo",
    ),
    ("Speaker {}", "Participante {}"),
];

pub(super) const RUSSIAN: &[(&str, &str)] = &[
    ("Voice recognition", "Распознавание голосов"),
    (
        "Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings",
        "Распознавание знакомых голосов с CAM++. Голосовые отпечатки новых и прошлых встреч хранятся локально в зашифрованном виде. Проверяйте голоса во встречах",
    ),
    ("Speaker diarization", "Разделение говорящих"),
    (
        "Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device",
        "Различает удалённых собеседников по голосу в расшифровках встреч как Говорящий 1, Говорящий 2 и так далее на этом устройстве",
    ),
    ("Speaker {}", "Говорящий {}"),
];

pub(super) const HUNGARIAN: &[(&str, &str)] = &[
    ("Voice recognition", "Hangazonosítás"),
    (
        "Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings",
        "Visszatérő hangok felismerése a CAM++ segítségével. A korábbi és új találkozók hanglenyomatainak helyi, titkosított tárolása. Ellenőrzés a találkozóknál",
    ),
    ("Speaker diarization", "Beszélők szétválasztása"),
    (
        "Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device",
        "Hang alapján megkülönbözteti a távoli beszélőket a megbeszélések átirataiban mint 1. beszélő, 2. beszélő és így tovább, ezen az eszközön",
    ),
    ("Speaker {}", "{}. beszélő"),
];

pub(super) const TURKISH: &[(&str, &str)] = &[
    ("Voice recognition", "Ses tanıma"),
    (
        "Recognise recurring voices with CAM++. Store encrypted voiceprints locally for new and past meetings. Review voices in Meetings",
        "CAM++ ile tekrar eden sesleri tanıyın. Yeni ve eski toplantıların ses izlerini yerel olarak şifreli saklayın. Sesleri Toplantılar bölümünde inceleyin",
    ),
    ("Speaker diarization", "Konuşmacı ayrıştırma"),
    (
        "Tell remote speakers apart by voice in meeting transcripts as Speaker 1, Speaker 2, and so on, matched on this device",
        "Toplantı dökümlerinde uzaktaki konuşmacıları bu cihazda seslerine göre Konuşmacı 1, Konuşmacı 2 şeklinde ayırt eder",
    ),
    ("Speaker {}", "Konuşmacı {}"),
];
