fn main() -> iced::Result {
    iced::application(|| (), |_: &mut (), _: ()| {}, |_: &()| -> iced::Element<'_, ()> { iced::widget::text("torust").into() })
        .theme(|_: &()| iced::Theme::Dark)
        .run()
}
