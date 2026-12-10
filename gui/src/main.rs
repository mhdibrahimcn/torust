fn view(_: &()) -> iced::Element<'_, ()> {
    iced::widget::text("torust").into()
}

fn main() -> iced::Result {
    iced::application(|| (), |_: &mut (), _: ()| {}, view).theme(|_: &()| iced::Theme::Dark).run()
}
