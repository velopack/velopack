# Shared titles
title-update = { $app_title } అప్‌డేట్
title-setup = { $app_title } సెటప్
title-uninstall = { $app_title } అన్‌ఇన్‌స్టాల్
error-title = { $program_name } లోపం

# Shared buttons
btn-cancel = రద్దు చేయండి
btn-install-update = అప్‌డేట్ ఇన్‌స్టాల్ చేయండి
btn-install = ఇన్‌స్టాల్ చేయండి
btn-update = అప్‌డేట్ చేయండి
btn-downgrade = డౌన్‌గ్రేడ్ చేయండి
btn-repair = బాగుచేయండి
btn-open-log = లాగ్ తెరవండి
btn-open-install-dir = ఇన్‌స్టాల్ ఫోల్డర్ తెరవండి
btn-ok = సరే
# Elevation (dialogs_common.rs)
elevate-header = నిర్వాహక అనుమతి కావాలి
elevate-body = వెర్షన్ { $app_version } ఇన్‌స్టాల్ చేయడానికి { $app_title } కు నిర్వాహక అనుమతి కావాలి. ఈ అప్‌డేట్ కొనసాగించవచ్చా?

# Restart required (prerequisite.rs)
restart-header = రీస్టార్ట్ కావాలి
restart-body = సెటప్ కొనసాగడానికి ముందు కంప్యూటర్ రీస్టార్ట్ కావాలి. కంప్యూటర్ రీస్టార్ట్ చేసి, సెటప్ మళ్ళీ నడపండి.

# Missing dependencies (prerequisite.rs)
missing-deps-header = ఇంకా కొన్ని భాగాలు కావాలి
missing-deps-body = { $app_title } కు ముందు ఇవి ఇన్‌స్టాల్ అయి ఉండాలి: { $deps }. వాటిని ఇప్పుడు డౌన్‌లోడ్ చేసి ఇన్‌స్టాల్ చేయాలా?

# Uninstall with errors (uninstall)
uninstall-errors-header = అన్‌ఇన్‌స్టాల్ పూర్తయింది, కొన్ని సమస్యలు మిగిలాయి
uninstall-errors-body = { $app_title } అన్‌ఇన్‌స్టాల్ అయింది, కానీ కొన్ని ఫైళ్ళు లేదా ఫోల్డర్లు తీసివేయలేకపోయాం. వాటిని మీరే తొలగించవచ్చు, లేదా యాప్ మళ్ళీ ఇన్‌స్టాల్ చేసి అన్‌ఇన్‌స్టాల్ మళ్ళీ ప్రయత్నించవచ్చు.
uninstall-errors-log = వివరాలు ఇక్కడ సేవ్ అయ్యాయి: { $path }

# Overwrite/repair dialog (install.rs)
overwrite-already-installed = { $app_title } ఇప్పటికే ఇన్‌స్టాల్ అయి ఉంది
overwrite-repair-body = ఈ యాప్ మీ కంప్యూటర్‌లో ఇప్పటికే ఇన్‌స్టాల్ అయి ఉంది. అది సరిగా పని చేయకపోతే, మళ్ళీ ఇన్‌స్టాల్ చేసి బాగుచేయడానికి ప్రయత్నించవచ్చు.
overwrite-older-installed = { $app_title } ఇప్పటికే ఇన్‌స్టాల్ అయి ఉంది
overwrite-update-body = ఇప్పుడు వెర్షన్ { $old_version } ఇన్‌స్టాల్ అయి ఉంది. వెర్షన్ { $app_version } కు అప్‌డేట్ చేయాలా?
overwrite-newer-installed = { $app_title } యొక్క మరింత కొత్త వెర్షన్ ఇప్పటికే ఇన్‌స్టాల్ అయి ఉంది
overwrite-downgrade-body = ఇప్పుడు వెర్షన్ { $old_version } ఇన్‌స్టాల్ అయి ఉంది. అది ఈ ఇన్‌స్టాలర్ కంటే కొత్తది. డౌన్‌గ్రేడ్ సిఫార్సు చేయబడదు, సమస్యలు రావచ్చు. అయినా కొనసాగాలా?
overwrite-footer = ఇన్‌స్టాల్ అయిన చోటు: { $path }

# Uninstall complete (uninstall.rs)
uninstall-header = అన్‌ఇన్‌స్టాల్ పూర్తయింది
uninstall-body = యాప్ మీ కంప్యూటర్ నుండి తీసివేయబడింది.

# Uninstall progress (uninstall.rs)
uninstall-progress-header = { $app_title } అన్‌ఇన్‌స్టాల్ అవుతోంది
uninstall-progress-body = ఫైళ్ళు మరియు షార్ట్‌కట్‌లు తీసివేస్తోంది, వేచి ఉండండి...

# Install hook failed (install.rs)
install-hook-header = ఇన్‌స్టాల్ పాక్షికంగా విజయవంతమైంది
install-hook-body = ఇన్‌స్టాల్ పూర్తయింది, కానీ కొన్ని దశలు విఫలమై ఉండవచ్చు. యాప్ సరిగా పని చేయకపోతే, మళ్ళీ ఇన్‌స్టాల్ చేయండి లేదా యాప్ డెవలపర్‌ను సంప్రదించండి.

# Splash fallback (splash.rs)
splash-header = { $app_title } ఇన్‌స్టాల్ అవుతోంది
splash-body = { $app_title } { $app_version } సెటప్ అవుతోంది, వేచి ఉండండి...

# Dependency download (prerequisite.rs)
deps-download-header = కావలసిన భాగం డౌన్‌లోడ్ అవుతోంది
deps-download-body = { $dep_name } డౌన్‌లోడ్ అవుతోంది, వేచి ఉండండి...

# Apply progress (apply_*_impl.rs)
apply-header = అప్‌డేట్ ఇన్‌స్టాల్ అవుతోంది
apply-body = వెర్షన్ { $app_version } కు అప్‌డేట్ అవుతోంది, వేచి ఉండండి...

# Start error (start_windows_impl.rs)
start-corrupt-header = ఇన్‌స్టాల్ పాడైంది
start-corrupt-body = కొన్ని ఫైళ్ళు లేవు లేదా పాడయ్యాయి, కాబట్టి ఈ యాప్ స్టార్ట్ కాదు. సరిచేయడానికి యాప్ మళ్ళీ ఇన్‌స్టాల్ చేయండి.

# Generic error
error-header = ఏదో తప్పు జరిగింది

# Setup error (wix msi)
setup-error-header = సెటప్ కొనసాగలేకపోయింది
setup-disk-space-insufficient = { $app_title } ఇన్‌స్టాల్ కావడానికి కనీసం { $required_space } డిస్క్ స్థలం కావాలి. అందుబాటులో { $available_space } మాత్రమే ఉంది.
setup-windows-version-unsupported = ఈ ఇన్‌స్టాలర్‌కు Windows 7 SP1 లేదా తర్వాతి వెర్షన్ కావాలి. ఇది ఈ కంప్యూటర్‌లో పని చేయదు.
setup-embedded-zip-missing = లోపల ఉండాల్సిన zip ఫైల్ దొరకలేదు. యాప్ డెవలపర్‌ను సంప్రదించండి.
setup-os-version-required = ఈ యాప్‌కు Windows { $os_version } లేదా తర్వాతి వెర్షన్ కావాలి.
setup-cpu-arch-unsupported = ఈ యాప్ ({ $machine_arch }) మీ CPU ఆర్కిటెక్చర్‌కు సరిపోదు.
setup-stop-app-failed = యాప్ ఆపలేకపోయాం ({ $error }). యాప్ మూసివేసి, ఇన్‌స్టాలర్ మళ్ళీ నడపండి.
setup-remove-dir-failed = ఉన్న యాప్ ఫోల్డర్ తీసివేయలేకపోయాం. యాప్ మూసివేసి, ఇన్‌స్టాలర్ మళ్ళీ నడపండి. సమస్య అలాగే ఉంటే, Programs and Features లో ముందు అన్‌ఇన్‌స్టాల్ చేయండి, లేదా కంప్యూటర్ రీస్టార్ట్ చేయండి.
setup-update-exe-missing = ఈ ఇన్‌స్టాలర్‌లో కావలసిన ఫైల్ (Update.exe) లేదు. యాప్ డెవలపర్‌ను సంప్రదించండి.
setup-main-exe-missing = ప్యాకేజీలో ప్రధాన ఎగ్జిక్యూటబుల్ ఫైల్ దొరకలేదు. యాప్ డెవలపర్‌ను సంప్రదించండి.

# MSI Installer UI - Common
msi-dlg-title = { $app_title } సెటప్
msi-btn-back = &వెనక్కి
msi-btn-next = &తదుపరి
msi-btn-cancel = రద్దు చేయండి
msi-btn-finish = &ముగించండి
msi-btn-ok = సరే
msi-btn-yes = &అవును
msi-btn-no = &వద్దు
msi-btn-retry = &మళ్ళీ చేయండి
msi-btn-ignore = వ&దిలేయండి

# MSI Installer UI - Welcome Dialog
msi-welcome-title = { $app_title } సెటప్ విజార్డ్‌కు స్వాగతం
msi-welcome-description = సెటప్ విజార్డ్ మీ కంప్యూటర్‌లో { $app_title } ఇన్‌స్టాల్ చేస్తుంది. కొనసాగడానికి "తదుపరి" నొక్కండి, లేదా సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "రద్దు చేయండి" నొక్కండి.
msi-welcome-update-description = సెటప్ విజార్డ్ మీ కంప్యూటర్‌లో { $app_title } అప్‌డేట్ చేస్తుంది. కొనసాగడానికి "తదుపరి" నొక్కండి, లేదా సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "రద్దు చేయండి" నొక్కండి.

# MSI Installer UI - Exit Dialog
msi-exit-title = { $app_title } సెటప్ విజార్డ్ పూర్తయింది
msi-exit-description = సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "ముగించండి" నొక్కండి.
msi-exit-launch-checkbox = { $app_title } తెరవండి

# MSI Installer UI - Prepare Dialog
msi-prepare-title = { $app_title } సెటప్ విజార్డ్‌కు స్వాగతం
msi-prepare-description = ఇన్‌స్టాల్ ప్రక్రియలో మీకు మార్గనిర్దేశం చేయడానికి సెటప్ విజార్డ్ సిద్ధమవుతోంది. వేచి ఉండండి.

# MSI Installer UI - License Agreement Dialog
msi-license-title = తుది వినియోగదారు లైసెన్స్ ఒప్పందం
msi-license-description = ఈ లైసెన్స్ ఒప్పందాన్ని జాగ్రత్తగా చదవండి.
msi-license-checkbox = లైసెన్స్ ఒప్పందంలోని షరతులను నేను &అంగీకరిస్తున్నాను

# MSI Installer UI - Readme Dialog
msi-readme-title = చదవాల్సిన సమాచారం
msi-readme-description = కొనసాగడానికి ముందు ఈ సమాచారం చదవండి.

# MSI Installer UI - Install Scope Dialog
msi-scope-title = ఇన్‌స్టాల్ పరిధి
msi-scope-description = ఇన్‌స్టాల్ పరిధి ఎంచుకోండి.
msi-scope-per-user = కేవలం &మీ కోసం ఇన్‌స్టాల్ చేయండి
msi-scope-per-machine = &అందరి కోసం ఇన్‌స్టాల్ చేయండి
msi-scope-per-user-description = ప్రస్తుత ఖాతా కోసం మాత్రమే ఇన్‌స్టాల్ అవుతుంది
msi-scope-no-per-user-description = నిర్వాహక అనుమతి కావాలి
msi-scope-per-machine-description = నిర్వాహక అనుమతి కావాలి

# MSI Installer UI - Verify Ready Dialog
msi-ready-install-title = { $app_title } ఇన్‌స్టాల్ చేయడానికి సిద్ధం
msi-ready-install-text = ఇన్‌స్టాల్ మొదలుపెట్టడానికి "ఇన్‌స్టాల్ చేయండి" నొక్కండి. సెట్టింగ్‌లు చూడడానికి లేదా మార్చడానికి "వెనక్కి" నొక్కండి.
msi-ready-change-title = { $app_title } మార్చడానికి సిద్ధం
msi-ready-change-text = మార్పు మొదలుపెట్టడానికి "మార్చండి" నొక్కండి. సెట్టింగ్‌లు చూడడానికి లేదా మార్చడానికి "వెనక్కి" నొక్కండి.
msi-ready-repair-title = { $app_title } బాగుచేయడానికి సిద్ధం
msi-ready-repair-text = బాగుచేయడం మొదలుపెట్టడానికి "బాగుచేయండి" నొక్కండి. సెట్టింగ్‌లు చూడడానికి లేదా మార్చడానికి "వెనక్కి" నొక్కండి.
msi-ready-remove-title = { $app_title } తీసివేయడానికి సిద్ధం
msi-ready-remove-text = మీ కంప్యూటర్ నుండి { $app_title } తీసివేయడానికి "తీసివేయండి" నొక్కండి. సెట్టింగ్‌లు చూడడానికి లేదా మార్చడానికి "వెనక్కి" నొక్కండి.
msi-ready-update-title = { $app_title } అప్‌డేట్ చేయడానికి సిద్ధం
msi-ready-update-text = అప్‌డేట్ మొదలుపెట్టడానికి "అప్‌డేట్ చేయండి" నొక్కండి. సెట్టింగ్‌లు చూడడానికి లేదా మార్చడానికి "వెనక్కి" నొక్కండి.
msi-ready-btn-install = &ఇన్‌స్టాల్ చేయండి
msi-ready-btn-change = &మార్చండి
msi-ready-btn-repair = &బాగుచేయండి
msi-ready-btn-remove = &తీసివేయండి
msi-ready-btn-update = &అప్‌డేట్ చేయండి

# MSI Installer UI - Progress Dialog
msi-progress-installing-title = { $app_title } ఇన్‌స్టాల్ అవుతోంది
msi-progress-installing-text = సెటప్ విజార్డ్ { $app_title } ఇన్‌స్టాల్ చేస్తోంది. వేచి ఉండండి.
msi-progress-changing-title = { $app_title } మార్చబడుతోంది
msi-progress-changing-text = సెటప్ విజార్డ్ { $app_title } మారుస్తోంది. వేచి ఉండండి.
msi-progress-repairing-title = { $app_title } బాగుచేయబడుతోంది
msi-progress-repairing-text = సెటప్ విజార్డ్ { $app_title } బాగుచేస్తోంది. వేచి ఉండండి.
msi-progress-removing-title = { $app_title } తీసివేయబడుతోంది
msi-progress-removing-text = సెటప్ విజార్డ్ { $app_title } తీసివేస్తోంది. వేచి ఉండండి.
msi-progress-updating-title = { $app_title } అప్‌డేట్ అవుతోంది
msi-progress-updating-text = సెటప్ విజార్డ్ { $app_title } అప్‌డేట్ చేస్తోంది. వేచి ఉండండి.
msi-progress-status = స్థితి:

# MSI Installer UI - Maintenance Welcome Dialog
msi-maint-welcome-title = { $app_title } సెటప్ విజార్డ్‌కు స్వాగతం
msi-maint-welcome-description = సెటప్ విజార్డ్‌తో { $app_title } బాగుచేయవచ్చు లేదా తీసివేయవచ్చు. కొనసాగడానికి "తదుపరి" నొక్కండి, లేదా సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "రద్దు చేయండి" నొక్కండి.

# MSI Installer UI - Maintenance Type Dialog
msi-maint-type-title = ఇన్‌స్టాల్ మార్చండి, బాగుచేయండి లేదా తీసివేయండి
msi-maint-type-description = చేయాల్సిన పని ఎంచుకోండి.
msi-maint-change-button = &మార్చండి...
msi-maint-change-text = ఏ ఫీచర్లు ఇన్‌స్టాల్ కావాలో మార్చవచ్చు, ఒక్కో ఫీచర్‌ను విడిగా కూడా మార్చవచ్చు.
msi-maint-change-disabled = మార్చడం ఇప్పుడు అందుబాటులో లేదు.
msi-maint-repair-button = &బాగుచేయండి
msi-maint-repair-text = ఇటీవలి ఇన్‌స్టాల్‌లోని లోపాలు సరిచేస్తుంది. లేని లేదా పాడైన ఫైళ్ళు, షార్ట్‌కట్‌లు, రిజిస్ట్రీ ఎంట్రీలు సరిచేస్తుంది.
msi-maint-repair-disabled = బాగుచేయడం ఇప్పుడు అందుబాటులో లేదు.
msi-maint-remove-button = తీ&సివేయండి
msi-maint-remove-text = మీ కంప్యూటర్ నుండి { $app_title } తీసివేస్తుంది.
msi-maint-remove-disabled = తీసివేయడం ఇప్పుడు అందుబాటులో లేదు.

# MSI Installer UI - Cancel Dialog
msi-cancel-text = { $app_title } ఇన్‌స్టాల్ రద్దు చేయాలనుకుంటున్నారా?

# MSI Installer UI - Browse Dialog
msi-browse-title = గమ్యస్థాన ఫోల్డర్ మార్చండి
msi-browse-description = గమ్యస్థాన ఫోల్డర్‌కు వెళ్ళండి.
msi-browse-combo-label = &స్థానం:
msi-browse-path-label = &ఫోల్డర్ పేరు:

# MSI Installer UI - Invalid Directory Dialog
msi-invalid-dir-text = ఎంచుకున్న గమ్యస్థాన ఫోల్డర్ చెల్లదు, లేదా ఆ డ్రైవ్ రకానికి సపోర్ట్ లేదు.

# MSI Installer UI - Disk Cost Dialog
msi-disk-cost-title = డిస్క్ స్థల అవసరాలు
msi-disk-cost-description = ఎంచుకున్న ఫీచర్ల ఇన్‌స్టాల్‌కు కావలసిన డిస్క్ స్థలం.
msi-disk-cost-text = హైలైట్ అయిన వాల్యూమ్‌లలో ఎంచుకున్న ఫీచర్లకు సరిపడా డిస్క్ స్థలం లేదు. ఆ వాల్యూమ్‌ల నుండి కొన్ని ఫైళ్ళు తీసివేయవచ్చు, లేదా లోకల్ డ్రైవ్‌లో తక్కువ ఫీచర్లు ఇన్‌స్టాల్ చేయవచ్చు, లేదా వేరే గమ్యస్థాన డ్రైవ్ ఎంచుకోవచ్చు.

# MSI Installer UI - Error Dialog
msi-error-dlg-title = { $app_title } ఇన్‌స్టాలర్ సమాచారం

# MSI Installer UI - Fatal Error Dialog
msi-fatal-title = { $app_title } సెటప్ విజార్డ్ మధ్యలోనే ఆగిపోయింది
msi-fatal-description1 = { $app_title } సెటప్ ఆగిపోయింది. మీ సిస్టమ్‌లో ఏ మార్పూ లేదు. తర్వాత ఇన్‌స్టాల్ చేయాలంటే సెటప్ మళ్ళీ నడపండి.
msi-fatal-description2 = సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "ముగించండి" నొక్కండి.

# MSI Installer UI - User Exit Dialog
msi-user-exit-title = { $app_title } సెటప్ విజార్డ్ ఆగిపోయింది
msi-user-exit-description1 = { $app_title } సెటప్ ఆగిపోయింది. మీ సిస్టమ్‌లో ఏ మార్పూ లేదు. తర్వాత ఇన్‌స్టాల్ చేయాలంటే సెటప్ మళ్ళీ నడపండి.
msi-user-exit-description2 = సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "ముగించండి" నొక్కండి.

# MSI Installer UI - Files In Use Dialog
msi-files-in-use-title = ఫైళ్ళు వాడుకలో ఉన్నాయి
msi-files-in-use-description = అప్‌డేట్ కావాల్సిన కొన్ని ఫైళ్ళు ఇప్పుడు వాడుకలో ఉన్నాయి.
msi-files-in-use-text = ఈ సెటప్ అప్‌డేట్ చేయాల్సిన ఫైళ్ళను ఈ యాప్‌లు వాడుతున్నాయి. వాటిని మూసివేసి, ఇన్‌స్టాల్ కొనసాగడానికి "మళ్ళీ చేయండి" నొక్కండి, లేదా ఇన్‌స్టాల్ ఆపడానికి "నిష్క్రమించండి" నొక్కండి.
msi-files-in-use-exit = &నిష్క్రమించండి

# MSI Installer UI - Restart Manager Files In Use Dialog
msi-rm-files-in-use-title = ఫైళ్ళు వాడుకలో ఉన్నాయి
msi-rm-files-in-use-description = అప్‌డేట్ కావాల్సిన కొన్ని ఫైళ్ళు ఇప్పుడు వాడుకలో ఉన్నాయి.
msi-rm-files-in-use-text = ఈ సెటప్ అప్‌డేట్ చేయాల్సిన ఫైళ్ళను ఈ యాప్‌లు వాడుతున్నాయి. సెటప్ విజార్డ్ వాటిని మూసివేసి, సెటప్ పూర్తయిన తర్వాత మళ్ళీ తెరవడానికి ప్రయత్నించవచ్చు. లేదా మీరే మూసివేసి, కొనసాగడానికి "సరే" నొక్కండి.
msi-rm-files-in-use-use-rm = యాప్‌లను ఆటోమేటిక్‌గా &మూసివేసి, సెటప్ పూర్తయిన తర్వాత మళ్ళీ తెరవడానికి ప్రయత్నించండి.
msi-rm-files-in-use-dont-use-rm = యాప్‌లను మూసివేయ&వద్దు. (కంప్యూటర్ రీస్టార్ట్ చేయాల్సి వస్తుంది.)

# MSI Installer UI - Resume Dialog
msi-resume-title = { $app_title } సెటప్ విజార్డ్ కొనసాగుతోంది
msi-resume-description = సెటప్ విజార్డ్ మీ కంప్యూటర్‌లో { $app_title } ఇన్‌స్టాల్ పూర్తి చేస్తుంది. కొనసాగడానికి "ఇన్‌స్టాల్ చేయండి" నొక్కండి, లేదా సెటప్ విజార్డ్ నుండి బయటకు వెళ్ళడానికి "రద్దు చేయండి" నొక్కండి.
msi-resume-btn-install = &ఇన్‌స్టాల్ చేయండి

# MSI Installer UI - Downgrade Error
msi-downgrade-error = { $app_title } యొక్క మరింత కొత్త వెర్షన్ ఇప్పటికే ఇన్‌స్టాల్ అయి ఉంది.
