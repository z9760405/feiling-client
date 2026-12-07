use crate::api::{device_note::DeviceNote, ApiClient, API_CLIENT};
use dioxus::prelude::*;

#[component]
fn NoteField(initial: String, disabled: bool, oninput: EventHandler<String>) -> Element {
    rsx! {
        textarea { aria_label: "設備備註", name: "device_note", class: "w-full border rounded p-2 text-sm", rows: 3,
            disabled, initial_value: initial,
            oninput: move |event| oninput.call(event.value())
        }
    }
}

#[component]
pub fn DeviceNoteEditor() -> Element {
    let mut text = use_signal(String::new);
    let mut initial_text = use_signal(String::new);
    let mut field_generation = use_signal(|| 0_u64);
    let mut revision = use_signal(|| None::<i64>);
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    use_future(move || async move {
        busy.set(true);
        match API_CLIENT
            .get_or_init(ApiClient::new)
            .device_note(None)
            .await
        {
            Ok(note) => {
                initial_text.set(note.note.clone());
                text.set(note.note);
                revision.set(Some(note.revision));
                field_generation += 1;
            }
            Err(error) => message.set(error),
        }
        busy.set(false);
    });
    rsx! {
        section { class: "mt-4 border-t border-slate-200 pt-4",
            h2 { class: "text-sm font-semibold mb-2", "設備備註" }
            form { onsubmit: move |event| {
                event.prevent_default();
                let submitted = match event.get_first("device_note") {
                    Some(FormValue::Text(value)) => value,
                    _ => text(),
                };
                if busy() || submitted.chars().count()>1000 { return; }
                let Some(version)=revision() else { return; };
                text.set(submitted.clone());
                let note=DeviceNote{note:submitted,revision:version};
                busy.set(true);
                spawn(async move {
                    match API_CLIENT.get_or_init(ApiClient::new).device_note(Some(&note)).await {
                        Ok(value) => { revision.set(Some(value.revision)); message.set("已儲存".into()); }
                        Err(error) => message.set(error),
                    }
                    busy.set(false);
                });
            },
                // A keyed fragment remounts the uncontrolled field only on explicit reload.
                for generation in [field_generation()] {
                    NoteField { key: "{generation}", initial: initial_text(),
                        disabled: busy() || revision().is_none(),
                        oninput: move |value| {text.set(value);message.set(String::new());}
                    }
                }
                div { class: "flex items-center gap-3 mt-2 text-sm",
                    button { r#type: "submit", title: "儲存設備備註", class:"border rounded p-2", disabled: busy() || revision().is_none() || text().chars().count()>1000,
                        "儲存"
                    }
                    button { r#type: "button", title: "重新讀取備註，捨棄未儲存輸入", class:"border rounded p-2", disabled:busy(), onclick: move |_| {
                        busy.set(true);
                        spawn(async move {
                            match API_CLIENT.get_or_init(ApiClient::new).device_note(None).await {
                                Ok(value)=>{initial_text.set(value.note.clone());text.set(value.note);revision.set(Some(value.revision));field_generation += 1;message.set(String::new());},
                                Err(error)=>message.set(error),
                            }
                            busy.set(false);
                        });
                    }, "重新讀取" }
                    span { "{text().chars().count()} / 1000" }
                }
                p { role:"status", class:"text-sm mt-2 whitespace-pre-wrap break-words", "{message}" }
            }
        }
    }
}
