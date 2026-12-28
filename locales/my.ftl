# Shared titles
title-update = { $app_title } အပ်ဒိတ်
title-setup = { $app_title } ထည့်သွင်းမှု
title-uninstall = { $app_title } ဖြုတ်ခြင်း
error-title = { $program_name } အမှား

# Shared buttons
btn-cancel = ပယ်ဖျက်
btn-install-update = အပ်ဒိတ် ထည့်သွင်း
btn-install = ထည့်သွင်း
btn-update = အပ်ဒိတ်
btn-downgrade = ဒေါင်းဂရိတ်
btn-repair = ပြုပြင်
btn-open-log = လုပ်ဆောင်မှုမှတ်တမ်း ဖွင့်
btn-open-install-dir = ထည့်သွင်းထားသည့် ဖိုင်တွဲ ဖွင့်
btn-ok = အိုကေ
# Elevation (dialogs_common.rs)
elevate-header = စီမံခန့်ခွဲသူ ခွင့်ပြုချက် လိုသည်
elevate-body = ဗားရှင်း { $app_version } ထည့်သွင်းရန် { $app_title } သည် စီမံခန့်ခွဲသူ ခွင့်ပြုချက် လိုသည်။ ဤအပ်ဒိတ်ကို ဆက်လုပ်ခွင့် ပြုလိုပါသလား။

# Restart required (prerequisite.rs)
restart-header = ပြန်စတင်ရန် လိုသည်
restart-body = ထည့်သွင်းမှု ဆက်လုပ်နိုင်ရန် ကွန်ပျူတာကို အရင် ပြန်စတင်ရမည်။ ကွန်ပျူတာကို ပြန်စတင်ပြီး ထည့်သွင်းမှုကို ပြန်လုပ်ပါ။

# Missing dependencies (prerequisite.rs)
missing-deps-header = နောက်ထပ် အစိတ်အပိုင်းများ လိုသည်
missing-deps-body = { $app_title } အတွက် အောက်ပါတို့ကို အရင် ထည့်သွင်းရန် လိုသည် - { $deps }။ ယခု ဒေါင်းလုဒ်လုပ်ပြီး ထည့်သွင်းလိုပါသလား။

# Uninstall with errors (uninstall)
uninstall-errors-header = ဖြုတ်ပြီးပြီ၊ ပြဿနာအချို့ ကျန်သည်
uninstall-errors-body = { $app_title } ကို ဖြုတ်ပြီးပါပြီ။ ဖိုင် သို့မဟုတ် ဖိုင်တွဲအချို့ကို မဖယ်ရှားနိုင်ပါ။ ၎င်းတို့ကို ကိုယ်တိုင် ဖျက်နိုင်သည်၊ သို့မဟုတ် အက်ပ်ကို ပြန်ထည့်သွင်းပြီး ဖြုတ်ခြင်းကို ထပ်စမ်းနိုင်သည်။
uninstall-errors-log = အသေးစိတ်ကို ဤနေရာတွင် သိမ်းထားသည် - { $path }

# Overwrite/repair dialog (install.rs)
overwrite-already-installed = { $app_title } ကို ထည့်သွင်းထားပြီးဖြစ်သည်
overwrite-repair-body = ဤအက်ပ်ကို ကွန်ပျူတာတွင် ထည့်သွင်းထားပြီးဖြစ်သည်။ မှန်ကန်စွာ အလုပ်မလုပ်ပါက ပြန်ထည့်သွင်းပြီး ပြုပြင်ကြည့်နိုင်သည်။
overwrite-older-installed = { $app_title } ကို ထည့်သွင်းထားပြီးဖြစ်သည်
overwrite-update-body = ဗားရှင်း { $old_version } ကို ထည့်သွင်းထားသည်။ ဗားရှင်း { $app_version } သို့ အပ်ဒိတ်လုပ်လိုပါသလား။
overwrite-newer-installed = { $app_title } ၏ ပိုသစ်သည့် ဗားရှင်းကို ထည့်သွင်းထားပြီးဖြစ်သည်
overwrite-downgrade-body = ဗားရှင်း { $old_version } ကို ထည့်သွင်းထားသည်။ ၎င်းသည် ဤထည့်သွင်းမှု ပရိုဂရမ်ရှိ ဗားရှင်းထက် ပိုသစ်သည်။ ဒေါင်းဂရိတ်လုပ်ရန် အကြံမပြုပါ။ ပြဿနာဖြစ်နိုင်သည်။ မည်သို့ပင်ဖြစ်စေ ဆက်လုပ်လိုပါသလား။
overwrite-footer = ထည့်သွင်းထားသည့် နေရာ - { $path }

# Uninstall complete (uninstall.rs)
uninstall-header = ဖြုတ်ပြီးပါပြီ
uninstall-body = အက်ပ်ကို ကွန်ပျူတာမှ ဖယ်ရှားပြီးပါပြီ။

# Uninstall progress (uninstall.rs)
uninstall-progress-header = { $app_title } ကို ဖြုတ်နေသည်
uninstall-progress-body = ဖိုင်များနှင့် ဖြတ်လမ်းများကို ဖယ်ရှားနေသည်။ ခဏစောင့်ပါ...

# Install hook failed (install.rs)
install-hook-header = ထည့်သွင်းမှု တစ်စိတ်တစ်ပိုင်း ပြီးပါပြီ
install-hook-body = ထည့်သွင်းမှု ပြီးပါပြီ။ အဆင့်အချို့ မအောင်မြင်ခဲ့ခြင်း ဖြစ်နိုင်သည်။ အက်ပ် မှန်ကန်စွာ အလုပ်မလုပ်ပါက ပြန်ထည့်သွင်းပါ၊ သို့မဟုတ် အက်ပ် ရေးသူကို ဆက်သွယ်ပါ။

# Splash fallback (splash.rs)
splash-header = { $app_title } ကို ထည့်သွင်းနေသည်
splash-body = { $app_title } { $app_version } ကို ပြင်ဆင်နေသည်။ ခဏစောင့်ပါ...

# Dependency download (prerequisite.rs)
deps-download-header = လိုအပ်သည့် အစိတ်အပိုင်းကို ဒေါင်းလုဒ်လုပ်နေသည်
deps-download-body = { $dep_name } ကို ဒေါင်းလုဒ်လုပ်နေသည်။ ခဏစောင့်ပါ...

# Apply progress (apply_*_impl.rs)
apply-header = အပ်ဒိတ် ထည့်သွင်းနေသည်
apply-body = ဗားရှင်း { $app_version } သို့ အပ်ဒိတ်လုပ်နေသည်။ ခဏစောင့်ပါ...

# Start error (start_windows_impl.rs)
start-corrupt-header = ထည့်သွင်းမှု ပျက်စီးနေသည်
start-corrupt-body = ဖိုင်အချို့ ပျောက်နေခြင်း သို့မဟုတ် ပျက်စီးနေခြင်းကြောင့် ဤအက်ပ်ကို မစတင်နိုင်ပါ။ ပြင်ရန် အက်ပ်ကို ပြန်ထည့်သွင်းပါ။

# Generic error
error-header = တစ်ခုခု မှားသွားသည်

# Setup error (wix msi)
setup-error-header = ထည့်သွင်းမှုကို ဆက်မလုပ်နိုင်ပါ
setup-disk-space-insufficient = { $app_title } ထည့်သွင်းရန် အနည်းဆုံး ဒစ်ခ်နေရာ { $required_space } လိုသည်။ ရနိုင်သည်မှာ { $available_space } သာ ဖြစ်သည်။
setup-windows-version-unsupported = ဤထည့်သွင်းမှု ပရိုဂရမ်သည် Windows 7 SP1 သို့မဟုတ် နောက်ပိုင်း ဗားရှင်း လိုအပ်သည်။ လုပ်ဆောင်၍ မရပါ။
setup-embedded-zip-missing = အတွင်းထည့်ထားသည့် zip ဖိုင်ကို မတွေ့ပါ။ အက်ပ် ရေးသူကို ဆက်သွယ်ပါ။
setup-os-version-required = ဤအက်ပ်သည် Windows { $os_version } သို့မဟုတ် နောက်ပိုင်း ဗားရှင်း လိုအပ်သည်။
setup-cpu-arch-unsupported = ဤအက်ပ် ({ $machine_arch }) သည် သင့် CPU အမျိုးအစားနှင့် မကိုက်ညီပါ။
setup-stop-app-failed = အက်ပ်ကို မရပ်နိုင်ပါ ({ $error })။ အက်ပ်ကို ပိတ်ပြီး ထည့်သွင်းမှုကို ပြန်လုပ်ပါ။
setup-remove-dir-failed = ရှိနေသည့် အက်ပ် ဖိုင်တွဲကို မဖယ်ရှားနိုင်ပါ။ အက်ပ်ကို ပိတ်ပြီး ထည့်သွင်းမှုကို ပြန်လုပ်ပါ။ ဆက်ဖြစ်နေပါက Programs and Features တွင် အရင် ဖြုတ်ပါ၊ သို့မဟုတ် ကွန်ပျူတာကို ပြန်စတင်ပါ။
setup-update-exe-missing = ဤထည့်သွင်းမှု ပရိုဂရမ်တွင် မရှိမဖြစ် လိုအပ်သည့် ဖိုင် (Update.exe) မပါဝင်ပါ။ အက်ပ် ရေးသူကို ဆက်သွယ်ပါ။
setup-main-exe-missing = ပက်ကေ့ဂျ်ထဲတွင် ပင်မ ပရိုဂရမ်ကို မတွေ့ပါ။ အက်ပ် ရေးသူကို ဆက်သွယ်ပါ။

# MSI Installer UI - Common
msi-dlg-title = { $app_title } ထည့်သွင်းမှု
msi-btn-back = &နောက်သို့
msi-btn-next = &ရှေ့သို့
msi-btn-cancel = ပယ်ဖျက်
msi-btn-finish = &ပြီးပါပြီ
msi-btn-ok = အိုကေ
msi-btn-yes = &ဟုတ်ကဲ့
msi-btn-no = &မဟုတ်ပါ
msi-btn-retry = ထပ်&စမ်း
msi-btn-ignore = &လျစ်လျူရှု

# MSI Installer UI - Welcome Dialog
msi-welcome-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ်မှ ကြိုဆိုပါသည်
msi-welcome-description = ထည့်သွင်းမှု ဝစ်ဇတ်သည် ကွန်ပျူတာတွင် { $app_title } ကို ထည့်သွင်းမည်။ ဆက်လုပ်ရန် ‘ရှေ့သို့’ ကို နှိပ်ပါ၊ သို့မဟုတ် ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပယ်ဖျက်’ ကို နှိပ်ပါ။
msi-welcome-update-description = ထည့်သွင်းမှု ဝစ်ဇတ်သည် ကွန်ပျူတာတွင် { $app_title } ကို အပ်ဒိတ်လုပ်မည်။ ဆက်လုပ်ရန် ‘ရှေ့သို့’ ကို နှိပ်ပါ၊ သို့မဟုတ် ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပယ်ဖျက်’ ကို နှိပ်ပါ။

# MSI Installer UI - Exit Dialog
msi-exit-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ် ပြီးပါပြီ
msi-exit-description = ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပြီးပါပြီ’ ကို နှိပ်ပါ။
msi-exit-launch-checkbox = { $app_title } ကို ဖွင့်ပါ

# MSI Installer UI - Prepare Dialog
msi-prepare-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ်မှ ကြိုဆိုပါသည်
msi-prepare-description = ထည့်သွင်းမှု ဝစ်ဇတ်က ထည့်သွင်းခြင်းကို လမ်းညွှန်ရန် ပြင်ဆင်နေသည်။ ခဏစောင့်ပါ။

# MSI Installer UI - License Agreement Dialog
msi-license-title = အသုံးပြုသူ လိုင်စင် သဘောတူညီချက်
msi-license-description = အောက်ပါ လိုင်စင် သဘောတူညီချက်ကို သေချာဖတ်ပါ။
msi-license-checkbox = လိုင်စင် သဘောတူညီချက်ပါ စည်းကမ်းများကို &လက်ခံပါသည်

# MSI Installer UI - Readme Dialog
msi-readme-title = ဖတ်ရန် အချက်အလက်
msi-readme-description = ဆက်မလုပ်မီ အောက်ပါ အချက်အလက်ကို ဖတ်ပါ။

# MSI Installer UI - Install Scope Dialog
msi-scope-title = ထည့်သွင်းမည့် အတိုင်းအတာ
msi-scope-description = ထည့်သွင်းမည့် အတိုင်းအတာကို ရွေးပါ။
msi-scope-per-user = &သင်တစ်ဦးတည်းအတွက် ထည့်သွင်း
msi-scope-per-machine = &အသုံးပြုသူအားလုံးအတွက် ထည့်သွင်း
msi-scope-per-user-description = လက်ရှိ အသုံးပြုသူအတွက်သာ ထည့်သွင်းသည်
msi-scope-no-per-user-description = စီမံခန့်ခွဲသူ ခွင့်ပြုချက် လိုသည်
msi-scope-per-machine-description = စီမံခန့်ခွဲသူ ခွင့်ပြုချက် လိုသည်

# MSI Installer UI - Verify Ready Dialog
msi-ready-install-title = { $app_title } ထည့်သွင်းရန် အသင့်ဖြစ်ပါပြီ
msi-ready-install-text = ထည့်သွင်းခြင်း စတင်ရန် ‘ထည့်သွင်း’ ကို နှိပ်ပါ။ ဆက်တင်များ ကြည့်ရန် သို့မဟုတ် ပြင်ရန် ‘နောက်သို့’ ကို နှိပ်ပါ။
msi-ready-change-title = { $app_title } ပြောင်းလဲရန် အသင့်ဖြစ်ပါပြီ
msi-ready-change-text = ပြောင်းလဲခြင်း စတင်ရန် ‘ပြောင်းလဲ’ ကို နှိပ်ပါ။ ဆက်တင်များ ကြည့်ရန် သို့မဟုတ် ပြင်ရန် ‘နောက်သို့’ ကို နှိပ်ပါ။
msi-ready-repair-title = { $app_title } ပြုပြင်ရန် အသင့်ဖြစ်ပါပြီ
msi-ready-repair-text = ပြုပြင်ခြင်း စတင်ရန် ‘ပြုပြင်’ ကို နှိပ်ပါ။ ဆက်တင်များ ကြည့်ရန် သို့မဟုတ် ပြင်ရန် ‘နောက်သို့’ ကို နှိပ်ပါ။
msi-ready-remove-title = { $app_title } ဖယ်ရှားရန် အသင့်ဖြစ်ပါပြီ
msi-ready-remove-text = ကွန်ပျူတာမှ { $app_title } ကို ဖယ်ရှားရန် ‘ဖယ်ရှား’ ကို နှိပ်ပါ။ ဆက်တင်များ ကြည့်ရန် သို့မဟုတ် ပြင်ရန် ‘နောက်သို့’ ကို နှိပ်ပါ။
msi-ready-update-title = { $app_title } အပ်ဒိတ်လုပ်ရန် အသင့်ဖြစ်ပါပြီ
msi-ready-update-text = အပ်ဒိတ် စတင်ရန် ‘အပ်ဒိတ်’ ကို နှိပ်ပါ။ ဆက်တင်များ ကြည့်ရန် သို့မဟုတ် ပြင်ရန် ‘နောက်သို့’ ကို နှိပ်ပါ။
msi-ready-btn-install = &ထည့်သွင်း
msi-ready-btn-change = ပြောင်း&လဲ
msi-ready-btn-repair = &ပြုပြင်
msi-ready-btn-remove = &ဖယ်ရှား
msi-ready-btn-update = &အပ်ဒိတ်

# MSI Installer UI - Progress Dialog
msi-progress-installing-title = { $app_title } ကို ထည့်သွင်းနေသည်
msi-progress-installing-text = ထည့်သွင်းမှု ဝစ်ဇတ်က { $app_title } ကို ထည့်သွင်းနေသည်။ ခဏစောင့်ပါ။
msi-progress-changing-title = { $app_title } ကို ပြောင်းလဲနေသည်
msi-progress-changing-text = ထည့်သွင်းမှု ဝစ်ဇတ်က { $app_title } ကို ပြောင်းလဲနေသည်။ ခဏစောင့်ပါ။
msi-progress-repairing-title = { $app_title } ကို ပြုပြင်နေသည်
msi-progress-repairing-text = ထည့်သွင်းမှု ဝစ်ဇတ်က { $app_title } ကို ပြုပြင်နေသည်။ ခဏစောင့်ပါ။
msi-progress-removing-title = { $app_title } ကို ဖယ်ရှားနေသည်
msi-progress-removing-text = ထည့်သွင်းမှု ဝစ်ဇတ်က { $app_title } ကို ဖယ်ရှားနေသည်။ ခဏစောင့်ပါ။
msi-progress-updating-title = { $app_title } ကို အပ်ဒိတ်လုပ်နေသည်
msi-progress-updating-text = ထည့်သွင်းမှု ဝစ်ဇတ်က { $app_title } ကို အပ်ဒိတ်လုပ်နေသည်။ ခဏစောင့်ပါ။
msi-progress-status = အခြေအနေ -

# MSI Installer UI - Maintenance Welcome Dialog
msi-maint-welcome-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ်မှ ကြိုဆိုပါသည်
msi-maint-welcome-description = ထည့်သွင်းမှု ဝစ်ဇတ်ဖြင့် { $app_title } ကို ပြုပြင်နိုင်သည် သို့မဟုတ် ဖယ်ရှားနိုင်သည်။ ဆက်လုပ်ရန် ‘ရှေ့သို့’ ကို နှိပ်ပါ၊ သို့မဟုတ် ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပယ်ဖျက်’ ကို နှိပ်ပါ။

# MSI Installer UI - Maintenance Type Dialog
msi-maint-type-title = ထည့်သွင်းမှုကို ပြောင်းလဲ၊ ပြုပြင်၊ သို့မဟုတ် ဖယ်ရှား
msi-maint-type-description = လုပ်ဆောင်လိုသည့် အရာကို ရွေးပါ။
msi-maint-change-button = ပြောင်း&လဲ...
msi-maint-change-text = မည်သည့် လုပ်ဆောင်ချက်များ ထည့်သွင်းမည်ကို ပြောင်းလဲနိုင်ပြီး လုပ်ဆောင်ချက်တစ်ခုချင်းကိုလည်း ပြောင်းလဲနိုင်သည်။
msi-maint-change-disabled = ပြောင်းလဲခြင်းကို ယခု မရနိုင်ပါ။
msi-maint-repair-button = &ပြုပြင်
msi-maint-repair-text = နောက်ဆုံး ထည့်သွင်းမှုရှိ အမှားများကို ပြင်သည်။ ပျောက်နေသော သို့မဟုတ် ပျက်စီးနေသော ဖိုင်များ၊ ဖြတ်လမ်းများနှင့် registry မှတ်တမ်းများကို ပြင်သည်။
msi-maint-repair-disabled = ပြုပြင်ခြင်းကို ယခု မရနိုင်ပါ။
msi-maint-remove-button = &ဖယ်ရှား
msi-maint-remove-text = ကွန်ပျူတာမှ { $app_title } ကို ဖယ်ရှားသည်။
msi-maint-remove-disabled = ဖယ်ရှားခြင်းကို ယခု မရနိုင်ပါ။

# MSI Installer UI - Cancel Dialog
msi-cancel-text = { $app_title } ထည့်သွင်းခြင်းကို ပယ်ဖျက်ရန် သေချာပါသလား။

# MSI Installer UI - Browse Dialog
msi-browse-title = ထည့်သွင်းမည့် ဖိုင်တွဲကို ပြောင်းပါ
msi-browse-description = ထည့်သွင်းမည့် ဖိုင်တွဲကို ရှာဖွေ ရွေးချယ်ပါ။
msi-browse-combo-label = &နေရာ -
msi-browse-path-label = &ဖိုင်တွဲ အမည် -

# MSI Installer UI - Invalid Directory Dialog
msi-invalid-dir-text = ရွေးထားသည့် ဖိုင်တွဲသည် မမှန်ပါ၊ သို့မဟုတ် ထိုဒရိုက်ဗ်အမျိုးအစားကို မပံ့ပိုးပါ။

# MSI Installer UI - Disk Cost Dialog
msi-disk-cost-title = ဒစ်ခ်နေရာ လိုအပ်ချက်
msi-disk-cost-description = ရွေးထားသည့် လုပ်ဆောင်ချက်များ ထည့်သွင်းရန် လိုသည့် ဒစ်ခ်နေရာ။
msi-disk-cost-text = အရောင်ခြယ်ထားသည့် အကန့်များတွင် ရွေးထားသည့် လုပ်ဆောင်ချက်များအတွက် ဒစ်ခ်နေရာ မလုံလောက်ပါ။ ထိုအကန့်များမှ ဖိုင်အချို့ ဖယ်နိုင်သည်၊ သို့မဟုတ် စက်တွင်း ဒရိုက်ဗ်တွင် လုပ်ဆောင်ချက် နည်းနည်းသာ ထည့်သွင်းနိုင်သည်၊ သို့မဟုတ် ထည့်သွင်းရန် အခြား ဒရိုက်ဗ်ကို ရွေးနိုင်သည်။

# MSI Installer UI - Error Dialog
msi-error-dlg-title = { $app_title } ထည့်သွင်းမှု အချက်အလက်

# MSI Installer UI - Fatal Error Dialog
msi-fatal-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ် မပြီးဆုံးမီ ရပ်သွားသည်
msi-fatal-description1 = { $app_title } ထည့်သွင်းမှု ရပ်သွားသည်။ စနစ်တွင် ဘာမျှ မပြောင်းပါ။ နောက်မှ ထည့်သွင်းလိုပါက ထည့်သွင်းမှုကို ပြန်လုပ်ပါ။
msi-fatal-description2 = ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပြီးပါပြီ’ ကို နှိပ်ပါ။

# MSI Installer UI - User Exit Dialog
msi-user-exit-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ် ရပ်သွားသည်
msi-user-exit-description1 = { $app_title } ထည့်သွင်းမှု ရပ်သွားသည်။ စနစ်တွင် ဘာမျှ မပြောင်းပါ။ နောက်မှ ထည့်သွင်းလိုပါက ထည့်သွင်းမှုကို ပြန်လုပ်ပါ။
msi-user-exit-description2 = ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပြီးပါပြီ’ ကို နှိပ်ပါ။

# MSI Installer UI - Files In Use Dialog
msi-files-in-use-title = သုံးနေဆဲ ဖိုင်များ
msi-files-in-use-description = အပ်ဒိတ်လုပ်ရန် လိုသည့် ဖိုင်အချို့ကို ယခု သုံးနေသည်။
msi-files-in-use-text = ဤထည့်သွင်းမှုက အပ်ဒိတ်လုပ်ရမည့် ဖိုင်များကို အောက်ပါ အက်ပ်များ သုံးနေသည်။ ၎င်းတို့ကို ပိတ်ပြီး ဆက်လုပ်ရန် ‘ထပ်စမ်း’ ကို နှိပ်ပါ၊ သို့မဟုတ် ထည့်သွင်းမှုကို ရပ်ရန် ‘ထွက်’ ကို နှိပ်ပါ။
msi-files-in-use-exit = &ထွက်

# MSI Installer UI - Restart Manager Files In Use Dialog
msi-rm-files-in-use-title = သုံးနေဆဲ ဖိုင်များ
msi-rm-files-in-use-description = အပ်ဒိတ်လုပ်ရန် လိုသည့် ဖိုင်အချို့ကို ယခု သုံးနေသည်။
msi-rm-files-in-use-text = ဤထည့်သွင်းမှုက အပ်ဒိတ်လုပ်ရမည့် ဖိုင်များကို အောက်ပါ အက်ပ်များ သုံးနေသည်။ ထည့်သွင်းမှု ဝစ်ဇတ်က ၎င်းတို့ကို ပိတ်ပြီး ထည့်သွင်းမှု ပြီးသောအခါ ပြန်ဖွင့်ရန် ကြိုးစားနိုင်သည်။ သို့မဟုတ် ကိုယ်တိုင် ပိတ်ပြီး ဆက်လုပ်ရန် ‘အိုကေ’ ကို နှိပ်ပါ။
msi-rm-files-in-use-use-rm = အက်ပ်များကို အလိုအလျောက် &ပိတ်ပြီး ထည့်သွင်းမှု ပြီးသောအခါ ပြန်ဖွင့်ရန် ကြိုးစားပါ။
msi-rm-files-in-use-dont-use-rm = အက်ပ်များကို &မပိတ်ပါနှင့်။ (ကွန်ပျူတာကို ပြန်စတင်ရန် လိုမည်။)

# MSI Installer UI - Resume Dialog
msi-resume-title = { $app_title } ထည့်သွင်းမှု ဝစ်ဇတ်ကို ဆက်လုပ်နေသည်
msi-resume-description = ထည့်သွင်းမှု ဝစ်ဇတ်သည် ကွန်ပျူတာတွင် { $app_title } ထည့်သွင်းခြင်းကို ပြီးအောင် လုပ်မည်။ ဆက်လုပ်ရန် ‘ထည့်သွင်း’ ကို နှိပ်ပါ၊ သို့မဟုတ် ထည့်သွင်းမှု ဝစ်ဇတ်မှ ထွက်ရန် ‘ပယ်ဖျက်’ ကို နှိပ်ပါ။
msi-resume-btn-install = &ထည့်သွင်း

# MSI Installer UI - Downgrade Error
msi-downgrade-error = { $app_title } ၏ ပိုသစ်သည့် ဗားရှင်းကို ထည့်သွင်းထားပြီးဖြစ်သည်။
