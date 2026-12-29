![antidorm: bilgisayarını uyanık tutar](docs/assets/banner.png)

# antidorm

[![CI](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml/badge.svg)](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml) · [English](README.md) · **Türkçe**

**İş bitene kadar bilgisayarın uyanık kalsın.**

İndirme, derleme veya video dönüştürme için güç planını değiştirmene gerek yok. Tek dosya, yönetici yetkisi gerekmez, fare hareketi taklit etmez.

```sh
antidorm 2h                # Terminali kapatsan da süre işlemeye devam eder
antidorm -- cargo build    # Ya da yalnızca bu komut çalışırken uyanık tut
antidorm status            # Arka plandaki süreyi kontrol et
antidorm off               # Süre dolmadan bitir
```

Windows 11’deki [bir ölçümde](docs/benchmarks.md) boşta çalışan arka plan süreci **1,10–1,19 MiB özel bellek** kullandı.

![antidorm 2h, antidorm -d ve antidorm off komutlarının gerçek çıktısı](docs/assets/session.png)

> **Windows 11** için geliştirildi, Windows 11'de kullanılıyor. Linux ve macOS sürümleri de var ama henüz gerçek bir bilgisayarda denenmedi; yalnızca otomatik derleme ve testlerden geçti.

## Kurulum

> **Sürüm notu:** Aşağıdaki betikler son yayımlanan sürümü kurar. 0.1.1’de `extend`, `doctor`, `is-active`, `status --short`, `status --json`, `--ac-only` ve ön plan komutları için süre sınırı veya etkin koruma sayısı yok. Bu dalı denemek için `cargo build --release --locked` ile derle ve `target/release` içindeki dosyayı çalıştır.

**Betik çalıştırmadan kullanmak için** [Releases](https://github.com/ahseyg/antidorm/releases) sayfasından sistemine uygun dosyayı seç. SHA-256 değerini yanındaki `.sha256` dosyasıyla karşılaştır. Windows’ta `Get-FileHash` kullanabilirsin. Dosyanın adını `antidorm.exe` yapıp bulunduğu klasörden `./antidorm.exe 2h` çalıştırabilirsin. Kurulum gerekmez.

**Windows x64**, PowerShell'de:

```powershell
irm https://raw.githubusercontent.com/ahseyg/antidorm/main/install.ps1 | iex
```

**Linux x64 veya Apple Silicon işlemcili macOS** (deneysel):

```sh
curl -fsSL https://raw.githubusercontent.com/ahseyg/antidorm/main/install.sh | sh
```

Yeni bir terminal aç ve dene:

```sh
antidorm 1m
antidorm status    # açık mı, ne zaman bitecek
antidorm off       # hemen kapat
```

Güncellemek için önce `antidorm off` yaz, sonra kurulum komutunu yeniden çalıştır. Kaldırmak için `antidorm uninstall` yaz.

Herkese açık kaynak kodunu [Rust](https://rustup.rs) ile kurmak için: `cargo install --locked --git https://github.com/ahseyg/antidorm`

## Kullanım

| Ne kadar uyanık kalsın? | Komut |
|---|---|
| İki saat | `antidorm 2h` |
| 45 dakika, ekran da açık | `antidorm 45 -d` |
| Saat 18:30'a kadar | `antidorm --until 18:30` |
| Ben kapatana kadar | `antidorm on` |
| Çalışan bir program kapanana kadar | `antidorm --pid 1234` |
| Bir komut bitene kadar | `antidorm -- cargo build` |

Arka planda çalışır, `antidorm off` ile kapanır. Yalnızca `antidorm` yazarsan açıksa kapanır; kapalıysa açılır ve sen kapatana kadar açık kalır.

- Süre `30s`, `45`, `90m`, `1.5h`, `1h30m` veya `2d` gibi yazılır. Yalnız sayı dakika demektir.
- `-d` eklemezsen ekran kapanabilir.
- Zaten açıkken `antidorm -d` yazarsan bitiş saati değişmez, ekran da açık kalır. `antidorm 3h` ise o andan başlayarak üç saatlik yeni bir süre başlatır; ekran da açık kalsın istiyorsan `-d` seçeneğini yeniden ekle.
- `antidorm extend 30m` mevcut bitişe 30 dakika ekler. Ekran ayarı ve izlenen süreç korunur. Bitiş zamanı olmayan oturum uzatılamaz. Kalan süre en fazla 365 gün olabilir.
- `antidorm 8h --ac-only` yalnızca priz bağlantısı doğrulanırsa başlar. Yaklaşık beş saniyede bir kontrol eder; pilde veya güç kaynağı bilinmiyorsa arka plan oturumunu bitirir. Bilgisayarı uyutmaz ve izlenen programı kapatmaz. `extend` seçeneği korur; yeni süre verirken tekrar belirt.

### Komut çalıştırma

- `antidorm -- <komut>` terminalde kalır, komutla birlikte biter ve onun çıkış kodunu döndürür. `status` etkin ön plan korumalarının sayısını gösterir; komut adını veya argümanlarını göstermez. `off`, `is-active`, `status --short` ve `status --json` yalnızca arka plan oturumunu dikkate alır. Windows'ta `npm` yerine `npm.cmd` yaz; öbür `.cmd` ve `.bat` komutları için de aynısı geçerli.
- `antidorm 4h -- python train.py` komut bittiğinde veya dört saat dolduğunda uyku engelini bırakır. Süre dolunca komutu sonlandırmaz, bitmesini bekler ve çıkış kodunu döndürür.

### Durum ve tanılama

- `antidorm status --short` tek satır yazar. `antidorm is-active` sessizdir: arka plan süreci çalışıyorsa 0, kapalıysa 1 döner. Bunlar işletim sisteminin isteği uyguladığını doğrulamaz.
- `antidorm doctor` oturum başlatmadan durumu ve platform sınırlarını gösterir. Windows’ta Modern Standby desteğini ve mevcut güç kaynağı için etkin planın sürelerini okur. Linux ve macOS’ta yardımcı programı PATH üzerinde arar, uyku engelleme iznini sınamaz.
- `antidorm status --json` arka plan oturumunu tek JSON nesnesi olarak verir. `timing`: `off`, `timed`, `process`, `indefinite` veya `unknown`. `remaining_seconds`, `watch_pid` ve `display` bilinmiyorsa `null` olur. `request_acquired` işletim sisteminin davranışını değil canlı sinyali gösterir; `null` doğrulanamadı demektir.

## Neden antidorm?

- **Güç ayarını değiştirmek yerine:** süre bitince geri almayı hatırlaman gereken bir ayar yok.
- **PowerToys Awake kullanıyorsan:** tepsi simgesiyle çalışmayı seviyorsan değiştirmen gerekmiyor. Antidorm terminalden kullanılan bağımsız bir araç.
- **caffeinate kullanıyorsan:** temel fark, arka plandaki zamanlayıcıyı başka bir terminalden yönetebilmen. `antidorm -- cargo build` ise ayrı bir ön plan işi ve o komutla birlikte sona eriyor.

## Sınırlar

- Kapağı kapattığında, güç düğmesine bastığında veya Uyku’yu seçtiğinde bilgisayarın uyanık kalacağına güvenme. Linux’ta [systemd uyku kilidi](https://man7.org/linux/man-pages/man1/systemd-inhibit.1.html), masaüstü ortamına ve yetkilere göre elle başlatılan uykuyu da engelleyebilir.
- **Windows Modern Standby ve pil:** Windows, sistemi ve işlemi uyanık tutma isteklerini [sistemin uyku zaman aşımı dolduktan 5 dakika sonra](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-powersetrequest) sonlandırır. Süre antidorm başladığında başlamaz. Uzun işler için bilgisayarı prize tak.
- **Linux:** systemd gerekir. `-d` henüz çalışmaz. SSH, cron veya bir servis üzerinden çalıştırırsan sistem izin vermeyebilir; antidorm bunu hata olarak yazar.
- Dosyalarda kod imzası yok; `.exe` dosyasını tarayıcıdan indirirsen Windows uyarı gösterebilir.

## Ayrıntılar

<details>
<summary>Bütün seçenekler ve çıkış kodları</summary>

- `-d`, `--display`: ekranı da açık tutar (Linux'ta henüz yok).
- `-a`, `--away`: Windows Away Mode ister (yalnızca Windows; Modern Standby varsa etkisizdir).
- `-q`, `--quiet`: yalnızca hataları yazar.
- `--until HH:MM`: saatin bir sonraki bu değere gelişi, 24 saat biçiminde. Süreyle birlikte kullanılamaz.
- `--pid N`: `N` numaralı süreç bitince kapanır. Süre veya `--until` da verilmişse hangisi önce gelirse.
- `--ac-only`: arka plan oturumu için priz bağlantısı gerektirir.
- `antidorm help` ve `antidorm version`.

Süre en fazla 365 gün olabilir. Çıkış kodları: `0` başarılı, `1` hata oldu, `2` yanlış kullanım. `is-active` kapalıyken de `1` döner. Ön plan komutları çalıştırılan programın çıkış kodunu döndürür.

</details>

<details>
<summary>antidorm status çıktısının tamamı</summary>

Geliştirme dalından örnek. Çalışan süreç görülebiliyor. Bu, işletim sisteminin isteği hâlâ uyguladığını kanıtlamaz.

```text
Status:        active
Mode:          system+display
Worker PID:    2752
OS request:    requested (SystemRequired,ExecutionRequired,DisplayRequired; enforcement unverified)
Started:       2026-12-27 19:29:59
Elapsed:       1s
Remaining:     1h 59m 59s (until 2026-12-27 21:29:59)
Waited PID:    none
Power source:  AC (battery 79%)
Last standby:  2026-12-27 03:51:06 (none during this session; event 506: on Modern Standby this also fires when the screen turns off)
Warnings:
  - Closing the lid, pressing the power button or choosing Sleep may override the request.
  - Modern Standby: on battery, Windows ends system and execution requests 5 minutes after the system sleep timeout expires.
```

</details>

<details>
<summary>Nereye kurulur, betik seçenekleri</summary>

Windows'ta betik `%LOCALAPPDATA%\Programs\antidorm` klasörüne kurar ve bu klasörü kullanıcı `PATH` değişkenine ekler. Linux ve macOS'ta `~/.local/bin` klasörüne kurar; klasör `PATH` içinde değilse söyler. İki betik de indirilen dosyayı SHA-256 özetiyle doğrular.

Betiklerin ortam değişkenleri:

- `ANTIDORM_INSTALL_DIR`: başka bir klasöre kurar, `PATH` değişmez.
- `ANTIDORM_FROM`: indirmek yerine bu yerel dosyayı kurar.
- `ANTIDORM_REPO`: başka bir GitHub deposundan (`sahip/depo`) indirir.

`antidorm uninstall` programı yalnızca varsayılan klasörden siler. Başka yere kurduysan yolunu yazar, dosyayı sen silersin.

</details>

[Nasıl çalışır (İngilizce)](docs/how-it-works.md) · [Değişiklikler (İngilizce)](CHANGELOG.md) · [GPL-3.0-or-later](LICENSE)
