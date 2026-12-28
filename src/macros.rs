/// 唯一必填项为 name，其余分组和其中的函数均可省略。
/// 每个已注册处理器必须可被多只股票同时调用。
#[macro_export]
macro_rules! export_strategy {
    (name: $name:expr $(, lifecycle: { $($life:ident : $lf:path),* $(,)? })?
        $(, market: { $($event:ident : $mf:path),* $(,)? })?
        $(, trade: { $($report:ident : $tf:path),* $(,)? })? $(,)?) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn get_api_version()->$crate::rows::BytesRef<'static>{
            $crate::rows::BytesRef::new($crate::get_api_version().as_bytes())
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn get_strategy_name()->$crate::rows::BytesRef<'static>{
            const NAME: &str=$name;
            $crate::rows::BytesRef::new(NAME.as_bytes())
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn tick_plugin()->*const $crate::abi::PluginApi {
            static API: std::sync::OnceLock<$crate::abi::PluginApi>=std::sync::OnceLock::new();
            API.get_or_init(||{
                #[allow(unused_mut)]
                let mut api=$crate::abi::PluginApi::default();
                $($(api.lifecycle.$life=Some({
                    unsafe extern "C" fn trampoline(ctx:&$crate::abi::Context<'_>)->i32{
                        $crate::abi::invoke(|| $lf(ctx))
                    }
                    trampoline
                });)*)?
                $($(api.market.$event=Some($crate::export_strategy!(@wrap $event, $mf));)*)?
                $($(api.trade.$report=Some($crate::export_strategy!(@wrap $report, $tf));)*)?
                api
            })
        }
    };
    (@wrap $field:ident, $handler:path) => {{
        unsafe extern "C" fn trampoline<'a>(ctx:&'a $crate::abi::Context<'a>,row:&'a $crate::abi::args::$field<'a>)->i32{
            $crate::abi::invoke(|| $handler(ctx,row))
        }
        trampoline
    }};
}
